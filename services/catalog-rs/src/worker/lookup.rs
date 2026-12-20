use std::collections::HashSet;

use serde_json::{json, Map, Value};
use sqlx::Row;

use super::{
    activity, approved_link, complete_owned_job, enqueue_musicbrainz, fail_owned_job, fetch_json,
    lock_owned_job, musicbrainz_id, source_paused, source_text, ArtistLink, ArtistWorker, CrawlJob,
    FetchError, IngestOutcome, MusicBrainz, WorkerError, MAX_APPROVED_LINKS,
};

const BAD: &str = "Invalid MusicBrainz lookup metadata";

#[derive(Debug)]
pub(super) struct Lookup {
    kind: &'static str,
    id: String,
    title: String,
    artist: String,
    genres: Vec<String>,
    artists: Vec<String>,
    albums: Vec<String>,
    metadata: Value,
    links: Vec<ArtistLink>,
}

fn target(job: &CrawlJob) -> Result<&'static str, FetchError> {
    if job.task.name() != "mb-lookup"
        || job.page != 0
        || musicbrainz_id(&job.id).as_deref() != Some(&job.id)
    {
        return Err(FetchError::Failed(BAD));
    }
    for kind in ["song", "album"] {
        let entity = format!("musicbrainz:global:{kind}:{}", job.id);
        if job.entity_key == entity && job.key == format!("mb-lookup:{entity}:0") {
            return Ok(kind);
        }
    }
    Err(FetchError::Failed(BAD))
}

fn list(value: Option<&Value>, max: usize) -> Result<&[Value], FetchError> {
    match value {
        None => Ok(&[]),
        Some(value) => value
            .as_array()
            .filter(|items| items.len() <= max)
            .map(Vec::as_slice)
            .ok_or(FetchError::Failed(BAD)),
    }
}

fn id(value: Option<&Value>) -> Result<String, FetchError> {
    value
        .and_then(Value::as_str)
        .and_then(musicbrainz_id)
        .ok_or(FetchError::Failed(BAD))
}

fn piece(value: Option<&Value>) -> Result<&str, FetchError> {
    let value = match value {
        None => "",
        Some(value) => value.as_str().ok_or(FetchError::Failed(BAD))?,
    };
    if value.chars().count() > 500 || value.chars().any(|c| c.is_control() && !c.is_whitespace()) {
        return Err(FetchError::Failed(BAD));
    }
    Ok(value)
}

fn parse(value: &Value, job: &CrawlJob) -> Result<Lookup, FetchError> {
    let kind = target(job)?;
    let row = value.as_object().ok_or(FetchError::Failed(BAD))?;
    let identifier = id(row.get("id"))?;
    if identifier != job.id {
        return Err(FetchError::Failed("MusicBrainz lookup ID mismatch"));
    }
    let title = source_text(row.get("title").ok_or(FetchError::Failed(BAD))?, 500)?;
    let mut artists = Vec::new();
    let mut albums = Vec::new();
    let mut artist_seen = HashSet::new();
    let mut album_seen = HashSet::new();
    let mut artist = String::new();
    for credit in list(row.get("artist-credit"), 100)? {
        let credit = credit.as_object().ok_or(FetchError::Failed(BAD))?;
        let credited = match credit.get("artist") {
            Some(value) => {
                let credited = value.as_object().ok_or(FetchError::Failed(BAD))?;
                let identifier = id(credited.get("id"))?;
                if artist_seen.insert(identifier.clone()) {
                    artists.push(identifier);
                }
                Some(credited)
            }
            None => None,
        };
        artist.push_str(if credit.contains_key("name") {
            piece(credit.get("name"))?
        } else {
            piece(credited.and_then(|a| a.get("name")))?
        });
        artist.push_str(piece(credit.get("joinphrase"))?);
    }
    if !artist.is_empty() {
        artist = source_text(&Value::String(artist), 500)?;
    }
    for release in list(row.get("releases"), 100)? {
        let release = release.as_object().ok_or(FetchError::Failed(BAD))?;
        if let Some(group) = release.get("release-group") {
            let group = group.as_object().ok_or(FetchError::Failed(BAD))?;
            let identifier = id(group.get("id"))?;
            if album_seen.insert(identifier.clone()) {
                albums.push(identifier);
            }
        }
    }
    let mut genres = Vec::new();
    let mut genre_seen = HashSet::new();
    for genre in list(row.get("genres"), 100)? {
        let name = source_text(genre.get("name").ok_or(FetchError::Failed(BAD))?, 100)?;
        if genre_seen.insert(name.clone()) && genres.len() < 20 {
            genres.push(name);
        }
    }
    let mut links = Vec::new();
    for relation in list(row.get("relations"), 500)? {
        let relation = relation.as_object().ok_or(FetchError::Failed(BAD))?;
        if let Some(url) = relation.get("url") {
            let url = url.as_object().ok_or(FetchError::Failed(BAD))?;
            if let Some(raw) = url.get("resource").and_then(Value::as_str) {
                if let Some(mut link) = approved_link(raw)? {
                    if link.provider == "wikidata"
                        || (link.provider == "amazon"
                            && reqwest::Url::parse(raw).ok().is_some_and(|url| {
                                url.path_segments().and_then(|mut parts| parts.nth_back(1))
                                    == Some("dp")
                            }))
                    {
                        link.kind = kind;
                    }
                    if let Some(i) = links.iter().position(|old: &ArtistLink| {
                        old.provider == link.provider && old.kind == link.kind && old.id == link.id
                    }) {
                        links[i] = link;
                    } else {
                        links.push(link);
                        if links.len() > MAX_APPROVED_LINKS {
                            return Err(FetchError::Failed(BAD));
                        }
                    }
                }
            }
        }
    }
    let mut metadata = Map::new();
    if kind == "song" {
        if let Some(value) = row.get("disambiguation") {
            let text = value.as_str().ok_or(FetchError::Failed(BAD))?;
            if text.chars().count() > 1000
                || text.chars().any(|c| c.is_control() && !c.is_whitespace())
            {
                return Err(FetchError::Failed(BAD));
            }
            metadata.insert(
                "disambiguation".into(),
                json!(text.split_whitespace().collect::<Vec<_>>().join(" ")),
            );
        }
        if let Some(value) = row.get("video") {
            metadata.insert(
                "video".into(),
                json!(value.as_bool().ok_or(FetchError::Failed(BAD))?),
            );
        }
        if let Some(value) = row.get("length").filter(|value| !value.is_null()) {
            let length = value
                .as_u64()
                .filter(|n| *n <= 86_400_000)
                .ok_or(FetchError::Failed(BAD))?;
            metadata.insert("duration_ms".into(), json!(length));
        }
    }
    Ok(Lookup {
        kind,
        id: identifier,
        title,
        artist,
        genres,
        artists,
        albums,
        metadata: Value::Object(metadata),
        links,
    })
}

pub(super) async fn fetch(
    provider: &MusicBrainz,
    job: &CrawlJob,
    kind: &str,
) -> Result<Lookup, FetchError> {
    if target(job)? != kind {
        return Err(FetchError::Failed(BAD));
    }
    let (resource, inc) = if kind == "song" {
        (
            "recording",
            "artist-credits+releases+release-groups+url-rels+genres",
        )
    } else {
        ("release-group", "artist-credits+url-rels+genres")
    };
    let request = provider
        .client
        .get(format!("{}/{resource}/{}", provider.base, job.id))
        .header(axum::http::header::ACCEPT, "application/json")
        .query(&[("fmt", "json"), ("inc", inc)]);
    parse(&fetch_json(request).await?, job)
}

async fn schedule_default(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    kind: &str,
    id: &str,
) -> Result<bool, sqlx::Error> {
    let entity = format!("musicbrainz:global:{kind}:{id}");
    let key = format!("mb-lookup:{entity}:0");
    sqlx::query(
        r#"INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,source,host)
           VALUES ($1,'mb-lookup',$2,'global',$3,$4,'musicbrainz','musicbrainz.org')
           ON CONFLICT(key) DO UPDATE SET priority=excluded.priority
           WHERE jobs.task COLLATE "C"='mb-lookup' AND jobs.entity_key COLLATE "C"=$2 COLLATE "C"
             AND jobs.country COLLATE "C"='global' AND jobs.kind COLLATE "C"=$3 COLLATE "C"
             AND jobs.provider_id COLLATE "C"=$4 COLLATE "C" AND jobs.page=0
             AND jobs.source COLLATE "C"='musicbrainz' AND jobs.host COLLATE "C"='musicbrainz.org'
             AND jobs.priority<excluded.priority"#,
    )
    .bind(&key)
    .bind(&entity)
    .bind(kind)
    .bind(id)
    .execute(&mut **tx)
    .await?;
    sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM jobs WHERE key=$1 AND key COLLATE "C"=$1 COLLATE "C"
             AND task COLLATE "C"='mb-lookup' AND entity_key COLLATE "C"=$2 COLLATE "C"
             AND country COLLATE "C"='global' AND kind COLLATE "C"=$3 COLLATE "C"
             AND provider_id COLLATE "C"=$4 COLLATE "C" AND page=0
             AND source COLLATE "C"='musicbrainz' AND host COLLATE "C"='musicbrainz.org'
             AND priority>'-Infinity'::float8 AND priority<'Infinity'::float8
             AND demand_priority>'-Infinity'::float8 AND demand_priority<'Infinity'::float8)"#,
    )
    .bind(key)
    .bind(entity)
    .bind(kind)
    .bind(id)
    .fetch_one(&mut **tx)
    .await
}

pub(super) async fn ingest(
    worker: &ArtistWorker,
    job: &CrawlJob,
    lookup: &Lookup,
) -> Result<IngestOutcome, WorkerError> {
    if target(job).ok() != Some(lookup.kind) || job.id != lookup.id {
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
    let old = sqlx::query(
        "SELECT key,source,origin,country,kind,provider_id,quality,title,artist,album,genres,url,document,revision,indexed_revision FROM entities WHERE key=$1 FOR UPDATE",
    ).bind(&job.entity_key).fetch_optional(&mut *tx).await?;
    let path = if lookup.kind == "song" {
        "recording"
    } else {
        "release-group"
    };
    let url = format!("https://musicbrainz.org/{path}/{}", job.id);
    let mut parts = vec![lookup.kind, lookup.title.as_str()];
    if !lookup.artist.is_empty() {
        parts.push(&lookup.artist);
    }
    parts.extend(lookup.genres.iter().map(String::as_str));
    let document = parts.join(" | ");
    let (is_new, accepted, changed, indexed) = if let Some(old) = &old {
        if old.try_get::<String, _>("key")? != job.entity_key
            || old.try_get::<String, _>("source")? != "musicbrainz"
            || old.try_get::<String, _>("origin")? != "musicbrainz"
            || old.try_get::<String, _>("country")? != "global"
            || old.try_get::<String, _>("kind")? != lookup.kind
            || old.try_get::<String, _>("provider_id")? != lookup.id
        {
            return Ok(IngestOutcome::Conflict);
        }
        let quality: i32 = old.try_get("quality")?;
        (
            false,
            quality <= 1,
            quality <= 1
                && (quality != 1
                    || old.try_get::<String, _>("title")? != lookup.title
                    || old.try_get::<String, _>("artist")? != lookup.artist
                    || !old.try_get::<String, _>("album")?.is_empty()
                    || old.try_get::<Vec<String>, _>("genres")? != lookup.genres
                    || old.try_get::<String, _>("url")? != url
                    || old.try_get::<String, _>("document")? != document),
            old.try_get::<Option<i64>, _>("indexed_revision")? == Some(old.try_get("revision")?),
        )
    } else {
        if budget >= worker.max_entities {
            return Ok(IngestOutcome::Capacity);
        }
        (true, true, true, false)
    };
    let artists: Vec<String> = lookup
        .artists
        .iter()
        .map(|id| format!("musicbrainz:global:artist:{id}"))
        .collect();
    let albums: Vec<String> = lookup
        .albums
        .iter()
        .map(|id| format!("musicbrainz:global:album:{id}"))
        .collect();
    let invalid: bool = sqlx::query_scalar(
        r#"WITH targets AS (
             SELECT unnest($2::text[]) AS key,'artist' AS kind
             UNION SELECT unnest($3::text[]),'album'
           )
           SELECT EXISTS(SELECT 1 FROM targets t JOIN entities e ON e.key=t.key
             WHERE e.key COLLATE "C"<>t.key COLLATE "C" OR e.source COLLATE "C"<>'musicbrainz'
               OR e.origin COLLATE "C"<>'musicbrainz' OR e.country COLLATE "C"<>'global'
               OR e.kind COLLATE "C"<>t.kind COLLATE "C"
               OR e.provider_id COLLATE "C"<>split_part(t.key,':',4) COLLATE "C")
           OR EXISTS(SELECT 1 FROM targets t JOIN edges e ON e.source=$1 AND e.target=t.key
             WHERE e.source COLLATE "C"<>$1 COLLATE "C" OR e.target COLLATE "C"<>t.key COLLATE "C"
               OR e.relation COLLATE "C"<>t.kind COLLATE "C")"#,
    )
    .bind(&job.entity_key)
    .bind(&artists)
    .bind(&albums)
    .fetch_one(&mut *tx)
    .await?;
    if invalid {
        return Ok(IngestOutcome::Conflict);
    }
    if lookup.kind == "song" {
        let identity = format!("musicbrainz:song:{}", job.id);
        sqlx::query("INSERT INTO canonical_songs(identity,canonical_id) VALUES ($1,$1) ON CONFLICT DO NOTHING")
            .bind(identity).execute(&mut *tx).await?;
    }
    if changed {
        sqlx::query("INSERT INTO source_metrics(source,entities,indexed) VALUES ('musicbrainz',$1,$2) ON CONFLICT(source) DO UPDATE SET entities=source_metrics.entities+excluded.entities,indexed=source_metrics.indexed+excluded.indexed")
            .bind(i64::from(is_new)).bind(if indexed { -1_i64 } else { 0 }).execute(&mut *tx).await?;
        sqlx::query(
            r#"INSERT INTO entities (key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
               VALUES ($1,'musicbrainz','musicbrainz',1,'global',$2,$3,$4,$5,'',$6,$7,$8)
               ON CONFLICT(key) DO UPDATE SET title=excluded.title,artist=excluded.artist,album='',
                 genres=excluded.genres,url=excluded.url,document=excluded.document,quality=1,
                 origin='musicbrainz',revision=nextval('entity_revision'),observed_at=now(),updated_at=now()"#,
        ).bind(&job.entity_key).bind(lookup.kind).bind(&job.id).bind(&lookup.title)
            .bind(&lookup.artist).bind(&lookup.genres).bind(&url).bind(&document).execute(&mut *tx).await?;
        sqlx::query(
            r#"INSERT INTO vector_outbox(key,revision) SELECT key,revision FROM entities WHERE key=$1
               ON CONFLICT(key) DO UPDATE SET revision=excluded.revision,due_at=now(),
                 attempts=0,dead=false,last_error=NULL"#,
        ).bind(&job.entity_key).execute(&mut *tx).await?;
    } else {
        sqlx::query("UPDATE entities SET observed_at=now() WHERE key=$1")
            .bind(&job.entity_key)
            .execute(&mut *tx)
            .await?;
    }
    if is_new {
        sqlx::query("UPDATE catalog_budget SET entities=entities+1 WHERE singleton=true")
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        r#"INSERT INTO edges(source,target,relation)
           SELECT $1,unnest($2::text[]),'artist'
           UNION ALL SELECT $1,unnest($3::text[]),'album' ON CONFLICT DO NOTHING"#,
    )
    .bind(&job.entity_key)
    .bind(&artists)
    .bind(&albums)
    .execute(&mut *tx)
    .await?;
    if lookup.kind == "song" {
        sqlx::query("INSERT INTO entity_annotations(key,metadata) VALUES ($1,($2::text)::jsonb) ON CONFLICT(key) DO UPDATE SET metadata=entity_annotations.metadata||excluded.metadata")
            .bind(&job.entity_key).bind(lookup.metadata.to_string()).execute(&mut *tx).await?;
    }
    let mut policy_blocked = false;
    for link in &lookup.links {
        if link.provider == "musicbrainz" {
            let key = format!("musicbrainz:global:{}:{}", link.kind, link.id);
            let invalid: bool = sqlx::query_scalar(
                r#"SELECT EXISTS(SELECT 1 FROM entities WHERE key=$1 AND
                   (key COLLATE "C"<>$1 COLLATE "C" OR source COLLATE "C"<>'musicbrainz'
                    OR origin COLLATE "C"<>'musicbrainz' OR country COLLATE "C"<>'global'
                    OR kind COLLATE "C"<>$2 COLLATE "C" OR provider_id COLLATE "C"<>$3 COLLATE "C"))"#,
            ).bind(key).bind(link.kind).bind(&link.id).fetch_one(&mut *tx).await?;
            if invalid {
                return Ok(IngestOutcome::Conflict);
            }
        }
        sqlx::query(
            r#"INSERT INTO entity_links(key,provider,kind,identifier,url) VALUES ($1,$2,$3,$4,$5)
               ON CONFLICT(key,provider,kind,identifier) DO NOTHING"#,
        )
        .bind(&job.entity_key)
        .bind(link.provider)
        .bind(link.kind)
        .bind(&link.id)
        .bind(&link.url)
        .execute(&mut *tx)
        .await?;
        let row = sqlx::query(
            "SELECT key,provider,kind,identifier,canonical_status FROM entity_links WHERE key=$1 AND provider=$2 AND kind=$3 AND identifier=$4",
        ).bind(&job.entity_key).bind(link.provider).bind(link.kind).bind(&link.id).fetch_one(&mut *tx).await?;
        if row.try_get::<String, _>("key")? != job.entity_key
            || row.try_get::<String, _>("provider")? != link.provider
            || row.try_get::<String, _>("kind")? != link.kind
            || row.try_get::<String, _>("identifier")? != link.id
        {
            return Ok(IngestOutcome::Conflict);
        }
        let status: String = row.try_get("canonical_status")?;
        if link.kind == lookup.kind
            && lookup.kind == "song"
            && link.provider != "amazon"
            && link.provider != "soundcloud"
            && status != "excluded"
        {
            policy_blocked = true;
        }
    }
    if policy_blocked {
        let reason = "MusicBrainz recording links require cross-provider policy review";
        if !fail_owned_job(&mut tx, job, reason, 86_400.0, true).await? {
            return Ok(IngestOutcome::LeaseLost);
        }
        activity(&mut tx, "deferred", &job.key, reason, 0).await?;
        tx.commit().await?;
        return Ok(IngestOutcome::PolicyDeferred);
    }
    if accepted && !schedule_default(&mut tx, lookup.kind, &lookup.id).await? {
        return Ok(IngestOutcome::Conflict);
    }
    for (kind, ids) in [("artist", &lookup.artists), ("album", &lookup.albums)] {
        for (index, id) in ids.iter().enumerate() {
            if accepted && !schedule_default(&mut tx, kind, id).await? {
                return Ok(IngestOutcome::Conflict);
            }
            if lookup.kind == "song"
                && demand != 0.0
                && index < 8
                && !enqueue_musicbrainz(&mut tx, "mb-lookup", kind, id, priority, demand).await?
            {
                return Ok(IngestOutcome::Conflict);
            }
        }
    }
    for link in &lookup.links {
        if link.provider == "musicbrainz"
            && !enqueue_musicbrainz(&mut tx, "mb-lookup", link.kind, &link.id, 5.0, 0.0).await?
        {
            return Ok(IngestOutcome::Conflict);
        }
    }
    if lookup.kind == "album"
        && !enqueue_musicbrainz(
            &mut tx,
            "mb-releases",
            "album",
            &lookup.id,
            priority,
            demand,
        )
        .await?
    {
        return Ok(IngestOutcome::Conflict);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::CrawlTask;
    use axum::{extract::OriginalUri, http::StatusCode, routing::get, Json, Router};
    use tokio::{net::TcpListener, sync::oneshot};
    use uuid::Uuid;

    const SONG: &str = "11111111-1111-4111-8111-111111111111";
    const ARTIST: &str = "22222222-2222-4222-8222-222222222222";
    const ALBUM: &str = "33333333-3333-4333-8333-333333333333";

    fn job(kind: &str) -> CrawlJob {
        let entity = format!("musicbrainz:global:{kind}:{SONG}");
        CrawlJob {
            key: format!("mb-lookup:{entity}:0"),
            entity_key: entity,
            id: SONG.into(),
            task: if kind == "song" {
                CrawlTask::SongLookup
            } else {
                CrawlTask::AlbumLookup
            },
            page: 0,
            token: Uuid::new_v4(),
            attempts: 0,
            admission: String::new(),
        }
    }

    #[test]
    fn identity_credits_relationships_and_annotations() {
        let value = json!({
            "id": SONG, "title": "  A   Song  ",
            "artist-credit": [
                {"artist":{"id":ARTIST,"name":"Artist"},"name":"Alias","joinphrase":" & "},
                {"artist":{"id":ARTIST,"name":"Artist"}}
            ],
            "releases": [
                {"release-group":{"id":ALBUM}}, {"release-group":{"id":ALBUM}}, {}
            ],
            "genres":[{"name":"Rock"},{"name":"Rock"}],
            "relations":[{"url":{"resource":"https://open.spotify.com/track/0123456789ABCDEFGHIJKL"}}],
            "disambiguation":" live   version ", "video":false, "length": 1234
        });
        let result = parse(&value, &job("song")).unwrap();
        assert_eq!(result.title, "A Song");
        assert_eq!(result.artist, "Alias & Artist");
        assert_eq!(result.artists, [ARTIST]);
        assert_eq!(result.albums, [ALBUM]);
        assert_eq!(result.genres, ["Rock"]);
        assert_eq!(
            result.metadata,
            json!({"disambiguation":"live version","video":false,"duration_ms":1234})
        );
        assert_eq!(result.links.len(), 1);
        assert_eq!(result.links[0].kind, "song");
        assert_eq!(result.links[0].provider, "spotify");
        let album = parse(&json!({"id": SONG,"title":"Album"}), &job("album")).unwrap();
        assert_eq!(album.kind, "album");
        assert!(album.artists.is_empty());
        assert!(album.albums.is_empty());
    }

    #[test]
    fn invalid_identity_and_budgets_are_rejected() {
        let j = job("song");
        for value in [
            json!({"id": ALBUM,"title":"wrong"}),
            json!({"id": SONG}),
            json!({"id": SONG,"title":"x","artist-credit":"bad"}),
            json!({"id": SONG,"title":"x","releases":[{"release-group":{"id":"bad"}}]}),
            json!({"id": SONG,"title":"x","relations":vec![json!({});501]}),
            json!({"id": SONG,"title":"x","genres":vec![json!({"name":"x"});101]}),
            json!({"id": SONG,"title":"x","length":86400001}),
            json!({"id": SONG,"title":"x","length":true}),
            json!({"id": SONG,"title":"x","video":1}),
            json!({"id": SONG,"title":"x","disambiguation":"x".repeat(1001)}),
        ] {
            assert!(parse(&value, &j).is_err(), "{value}");
        }
        let mut bad = job("song");
        bad.key.push('x');
        assert!(parse(&json!({"id": SONG,"title":"x"}), &bad).is_err());
    }

    #[test]
    fn url_relations_are_explicit_and_kind_aware() {
        let value = json!({
            "id":SONG, "title":"song", "relations":[
                {"url":{"resource":"https://www.wikidata.org/wiki/Q42"}},
                {"url":{"resource":"https://musicbrainz.org/release-group/33333333-3333-4333-8333-333333333333"}},
                {"url":{"resource":"https://soundcloud.com/artist/track"}},
                {"url":{"resource":"https://amazon.com/dp/B012345678"}},
                {"url":{"resource":"https://amazon.com/dp/albums/B012345678"}},
                {"url":{"resource":"https://musicbrainz.org.example/recording/11111111-1111-4111-8111-111111111111"}}
            ]
        });
        let result = parse(&value, &job("song")).unwrap();
        assert_eq!(result.links.len(), 5);
        assert_eq!(
            (result.links[0].provider, result.links[0].kind),
            ("wikidata", "song")
        );
        assert_eq!(
            (result.links[1].provider, result.links[1].kind),
            ("musicbrainz", "album")
        );
        assert_eq!(
            (result.links[2].provider, result.links[2].kind),
            ("soundcloud", "song")
        );
        assert_eq!(
            (result.links[3].provider, result.links[3].kind),
            ("amazon", "song")
        );
        assert_eq!(
            (result.links[4].provider, result.links[4].kind),
            ("amazon", "album")
        );
    }

    #[tokio::test]
    async fn lookup_fetch_uses_exact_resource_and_propagates_429() {
        let (sender, receiver) = oneshot::channel();
        let sender = std::sync::Arc::new(std::sync::Mutex::new(Some(sender)));
        let app = Router::new()
            .route(
                "/ws/2/recording/{id}",
                get(move |OriginalUri(uri): OriginalUri| {
                    let sender = sender.clone();
                    async move {
                        if let Some(sender) = sender.lock().unwrap().take() {
                            let _ = sender.send(uri);
                        }
                        Json(json!({"id":SONG,"title":"song"}))
                    }
                }),
            )
            .route(
                "/ws/2/release-group/{id}",
                get(|| async { (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "120")]) }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = MusicBrainz {
            client: reqwest::Client::new(),
            base: format!("http://{address}/ws/2"),
            next: tokio::sync::Mutex::new(None),
        };
        assert!(fetch(&provider, &job("song"), "song").await.is_ok());
        let uri = receiver.await.unwrap();
        assert_eq!(uri.path(), format!("/ws/2/recording/{SONG}"));
        let parsed = reqwest::Url::parse(&format!("http://localhost{uri}")).unwrap();
        let query = parsed
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(
            query.get("inc").unwrap(),
            "artist-credits+releases+release-groups+url-rels+genres"
        );
        assert_eq!(query.get("fmt").unwrap(), "json");
        assert!(matches!(fetch(&provider, &job("album"), "album").await,
            Err(FetchError::Deferred(_, seconds)) if seconds == 120.0));
        assert!(fetch(&provider, &job("song"), "album").await.is_err());
        server.abort();
    }

    #[tokio::test]
    async fn album_fetch_uses_release_group_detail_and_credits() {
        let (sender, receiver) = oneshot::channel();
        let sender = std::sync::Arc::new(std::sync::Mutex::new(Some(sender)));
        let app = Router::new().route(
            "/ws/2/release-group/{id}",
            get(move |OriginalUri(uri): OriginalUri| {
                let sender = sender.clone();
                async move {
                    if let Some(sender) = sender.lock().unwrap().take() {
                        let _ = sender.send(uri);
                    }
                    Json(json!({"id":SONG,"title":"Album","artist-credit":[
                        {"artist":{"id":ARTIST,"name":"Artist"}}
                    ]}))
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = MusicBrainz {
            client: reqwest::Client::new(),
            base: format!("http://{address}/ws/2"),
            next: tokio::sync::Mutex::new(None),
        };
        let result = fetch(&provider, &job("album"), "album").await.unwrap();
        assert_eq!(result.title, "Album");
        assert_eq!(result.artists, [ARTIST]);
        let uri = receiver.await.unwrap();
        assert_eq!(uri.path(), format!("/ws/2/release-group/{SONG}"));
        let parsed = reqwest::Url::parse(&format!("http://localhost{uri}")).unwrap();
        let query = parsed
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(query.get("inc").unwrap(), "artist-credits+url-rels+genres");
        assert_eq!(query.get("fmt").unwrap(), "json");
        server.abort();
    }

    #[tokio::test]
    async fn lookup_fetch_rejects_malformed_and_oversized_http_bodies() {
        let app = Router::new()
            .route(
                "/ws/2/recording/{id}",
                get(|| async {
                    (
                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                        "{",
                    )
                }),
            )
            .route(
                "/ws/2/release-group/{id}",
                get(|| async {
                    (
                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                        "x".repeat(crate::MAX_UPSTREAM_BYTES + 1),
                    )
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = MusicBrainz {
            client: reqwest::Client::new(),
            base: format!("http://{address}/ws/2"),
            next: tokio::sync::Mutex::new(None),
        };
        assert!(matches!(
            fetch(&provider, &job("song"), "song").await,
            Err(FetchError::Failed(_))
        ));
        assert!(matches!(
            fetch(&provider, &job("album"), "album").await,
            Err(FetchError::Failed(
                "MusicBrainz response exceeded the size limit"
            ))
        ));
        server.abort();
    }
}
