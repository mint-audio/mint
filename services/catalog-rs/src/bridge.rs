use std::sync::Arc;

use axum::{
    extract::{rejection::PathRejection, rejection::QueryRejection, Path, Query, Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use subtle::ConstantTimeEq;

use super::AppState;

const MAX_PAGE_BYTES: usize = 1_000_000;

pub(crate) fn validate_token(token: &str) -> bool {
    (32..=256).contains(&token.len()) && token.bytes().all(|byte| (b'!'..=b'~').contains(&byte))
}

pub(crate) fn router(token: String) -> Router<AppState> {
    assert!(validate_token(&token), "Invalid catalog bridge token");
    let expected = Arc::new(format!("Bearer {token}").into_bytes());
    Router::new()
        .route("/v1/artists/{artist_mbid}/albums", get(albums))
        .route(
            "/v1/albums/{release_group_mbid}/recordings",
            get(recordings),
        )
        .route_layer(middleware::from_fn_with_state(expected, guard))
}

struct PriorityBatch {
    add: Vec<String>,
    remove: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct PriorityResult {
    pub added: u64,
    pub removed: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PriorityError {
    InvalidBatch,
    Unavailable,
}

impl std::fmt::Display for PriorityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidBatch => "Invalid catalog priority batch",
            Self::Unavailable => "Catalog priorities unavailable",
        })
    }
}

impl std::error::Error for PriorityError {}

/// Return one ordered page of canonical MusicBrainz IDs owned by Mint's library.
pub async fn list_library_priorities(
    pool: &PgPool,
    after: &str,
) -> Result<Vec<String>, PriorityError> {
    if !after.is_empty() && !valid_mbid(after) {
        return Err(PriorityError::InvalidBatch);
    }
    let prefix = "musicbrainz:global:artist:";
    let mut transaction = pool.begin().await.map_err(|_| PriorityError::Unavailable)?;
    sqlx::query("SET LOCAL statement_timeout = '2000ms'")
        .execute(&mut *transaction)
        .await
        .map_err(|_| PriorityError::Unavailable)?;
    let keys: Vec<String> = sqlx::query_scalar(
        r#"SELECT entity_key FROM priority_artists
           WHERE provenance COLLATE "C"='mint-library'
             AND entity_key COLLATE "C">$1 COLLATE "C"
             AND entity_key COLLATE "C"<$2 COLLATE "C"
             AND entity_key COLLATE "C" ~
               '^musicbrainz:global:artist:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
           ORDER BY entity_key COLLATE "C" LIMIT 50"#,
    )
    .bind(format!("{prefix}{after}"))
    .bind(format!("{prefix}~"))
    .fetch_all(&mut *transaction)
    .await
    .map_err(|_| PriorityError::Unavailable)?;
    transaction
        .commit()
        .await
        .map_err(|_| PriorityError::Unavailable)?;
    keys.into_iter()
        .map(|key| {
            key.strip_prefix(prefix)
                .filter(|id| valid_mbid(id))
                .map(str::to_owned)
                .ok_or(PriorityError::Unavailable)
        })
        .collect()
}

/// Update only Mint-library priorities, validating every ID before opening a transaction.
pub async fn update_priorities(
    pool: &PgPool,
    add: &[String],
    remove: &[String],
) -> Result<PriorityResult, PriorityError> {
    let total = add.len().saturating_add(remove.len());
    if !(1..=100).contains(&total) || add.iter().chain(remove).any(|id| !valid_mbid(id)) {
        return Err(PriorityError::InvalidBatch);
    }
    let unique: std::collections::HashSet<_> = add.iter().chain(remove).collect();
    if unique.len() != total {
        return Err(PriorityError::InvalidBatch);
    }
    update_priorities_transaction(
        pool,
        PriorityBatch {
            add: add.to_vec(),
            remove: remove.to_vec(),
        },
    )
    .await
    .map_err(|_| PriorityError::Unavailable)
}

async fn update_priorities_transaction(
    pool: &PgPool,
    mut batch: PriorityBatch,
) -> Result<PriorityResult, ()> {
    batch.add.sort_unstable();
    batch.remove.sort_unstable();
    let mut transaction = pool.begin().await.map_err(|_| ())?;
    sqlx::query("SET LOCAL statement_timeout = '2000ms'")
        .execute(&mut *transaction)
        .await
        .map_err(|_| ())?;
    if sqlx::query("SELECT entities FROM catalog_budget WHERE singleton=true FOR UPDATE")
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|_| ())?
        .is_none()
    {
        return Err(());
    }

    let mut removed = 0;
    for id in &batch.remove {
        removed += sqlx::query(
            "DELETE FROM priority_artists WHERE entity_key=$1 AND provenance='mint-library'",
        )
        .bind(key("artist", id))
        .execute(&mut *transaction)
        .await
        .map_err(|_| ())?
        .rows_affected();
    }
    let mut added = 0;
    for id in &batch.add {
        let artist_key = key("artist", id);
        if sqlx::query(
            r#"SELECT 1 FROM entities WHERE key=$1 AND NOT
             (key COLLATE "C"=$1 COLLATE "C" AND source COLLATE "C"='musicbrainz'
              AND origin COLLATE "C"='musicbrainz' AND country COLLATE "C"='global'
              AND kind COLLATE "C"='artist' AND provider_id COLLATE "C"=$2 COLLATE "C")"#,
        )
        .bind(&artist_key)
        .bind(id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|_| ())?
        .is_some()
        {
            return Err(());
        }
        let inserted = sqlx::query(
            "INSERT INTO priority_artists(entity_key,provenance) VALUES ($1,'mint-library') \
             ON CONFLICT DO NOTHING",
        )
        .bind(&artist_key)
        .execute(&mut *transaction)
        .await
        .map_err(|_| ())?
        .rows_affected()
            != 0;
        if inserted {
            added += 1;
        }
        let job_key = format!("mb-lookup:{artist_key}:0");
        sqlx::query(
            r#"INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,priority,page,source,host,demand_priority)
             VALUES ($1,'mb-lookup',$2,'global','artist',$3,10,0,'musicbrainz','musicbrainz.org',0)
             ON CONFLICT(key) DO UPDATE SET priority=greatest(jobs.priority,excluded.priority)
             WHERE NOT jobs.dead AND jobs.key COLLATE "C"=excluded.key COLLATE "C"
               AND jobs.task COLLATE "C"='mb-lookup'
               AND jobs.entity_key COLLATE "C"=excluded.entity_key COLLATE "C"
               AND jobs.country COLLATE "C"='global' AND jobs.kind COLLATE "C"='artist'
               AND jobs.provider_id COLLATE "C"=excluded.provider_id COLLATE "C"
               AND jobs.page=0 AND jobs.source COLLATE "C"='musicbrainz'
               AND jobs.host COLLATE "C"='musicbrainz.org' AND jobs.priority<excluded.priority"#,
        )
        .bind(&job_key)
        .bind(&artist_key)
        .bind(id)
        .execute(&mut *transaction)
        .await
        .map_err(|_| ())?;
        if sqlx::query(
            r#"SELECT 1 FROM jobs WHERE key=$1 AND key COLLATE "C"=$1 COLLATE "C"
             AND NOT dead AND attempts BETWEEN 0 AND 7 AND due_at<>'infinity'::timestamptz
             AND lease_until<>'infinity'::timestamptz AND task COLLATE "C"='mb-lookup'
             AND entity_key COLLATE "C"=$2 COLLATE "C" AND country COLLATE "C"='global'
             AND kind COLLATE "C"='artist' AND provider_id COLLATE "C"=$3 COLLATE "C"
             AND page=0 AND source COLLATE "C"='musicbrainz'
             AND host COLLATE "C"='musicbrainz.org' FOR UPDATE"#,
        )
        .bind(&job_key)
        .bind(&artist_key)
        .bind(id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|_| ())?
        .is_none()
        {
            return Err(());
        }
        if inserted {
            sqlx::query(
                r#"UPDATE jobs j SET priority=greatest(j.priority,10),due_at=now(),ready=true
                   WHERE NOT j.dead AND j.lease_until<=now() AND j.attempts=0 AND j.last_error IS NULL
                     AND j.source='musicbrainz' AND j.host='musicbrainz.org' AND j.country='global'
                     AND j.source COLLATE "C"='musicbrainz' AND j.host COLLATE "C"='musicbrainz.org'
                     AND j.country COLLATE "C"='global'
                     AND j.provider_id COLLATE "C" ~
                       '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
                     AND (
                       (j.task COLLATE "C"='mb-lookup' AND j.page=0 AND j.kind COLLATE "C" IN ('artist','album','song'))
                       OR (j.task COLLATE "C" IN ('mb-albums','mb-songs') AND j.kind COLLATE "C"='artist')
                       OR (j.task COLLATE "C" IN ('mb-releases','mb-release') AND j.kind COLLATE "C"='album')
                     )
                     AND (
                       (j.task COLLATE "C"<>'mb-release'
                        AND j.entity_key COLLATE "C"=('musicbrainz:global:'||j.kind||':'||j.provider_id) COLLATE "C"
                        AND j.key COLLATE "C"=(j.task||':'||j.entity_key||':'||j.page) COLLATE "C")
                       OR (j.task COLLATE "C"='mb-release'
                        AND j.entity_key COLLATE "C" ~
                          '^musicbrainz:global:album:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
                        AND j.key COLLATE "C"=(j.task||':'||j.entity_key||':'||j.provider_id||':'||j.page) COLLATE "C")
                     )
                     AND (
                       (j.entity_key COLLATE "C"=$1 COLLATE "C" AND (
                         j.task COLLATE "C"='mb-lookup' OR EXISTS (
                           SELECT 1 FROM entities root
                           WHERE root.key=$1 AND root.key COLLATE "C"=$1 COLLATE "C"
                             AND root.source COLLATE "C"='musicbrainz' AND root.origin COLLATE "C"='musicbrainz'
                             AND root.country COLLATE "C"='global' AND root.kind COLLATE "C"='artist'
                             AND root.provider_id COLLATE "C"=$2 COLLATE "C"
                         )
                       )) OR EXISTS (
                         SELECT 1 FROM edges e
                         JOIN entities artist ON artist.key=e.target
                         JOIN entities child ON child.key=e.source
                         WHERE e.target=$1 AND e.target COLLATE "C"=$1 COLLATE "C"
                           AND e.relation COLLATE "C"='artist'
                           AND j.entity_key COLLATE "C"=child.key COLLATE "C"
                           AND artist.key COLLATE "C"=e.target COLLATE "C"
                           AND child.key COLLATE "C"=e.source COLLATE "C"
                           AND artist.source COLLATE "C"='musicbrainz' AND artist.origin COLLATE "C"='musicbrainz'
                           AND artist.country COLLATE "C"='global' AND artist.kind COLLATE "C"='artist'
                           AND artist.provider_id COLLATE "C"=$2 COLLATE "C"
                           AND child.source COLLATE "C"='musicbrainz' AND child.origin COLLATE "C"='musicbrainz'
                           AND child.country COLLATE "C"='global' AND child.kind COLLATE "C"=j.kind COLLATE "C"
                           AND child.key COLLATE "C"=('musicbrainz:global:'||child.kind||':'||child.provider_id) COLLATE "C"
                       )
                     )"#,
            )
            .bind(&artist_key)
            .bind(id)
            .execute(&mut *transaction)
            .await
            .map_err(|_| ())?;
        }
    }
    transaction.commit().await.map_err(|_| ())?;
    Ok(PriorityResult { added, removed })
}

async fn guard(State(expected): State<Arc<Vec<u8>>>, request: Request, next: Next) -> Response {
    let mut headers = request.headers().get_all(header::AUTHORIZATION).iter();
    let authorized = match (headers.next(), headers.next()) {
        (Some(value), None) => bool::from(value.as_bytes().ct_eq(expected.as_slice())),
        _ => false,
    };
    let mut response = if authorized {
        next.run(request).await
    } else {
        error(StatusCode::UNAUTHORIZED, "Unauthorized")
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

pub(crate) fn error(status: StatusCode, detail: &'static str) -> Response {
    (status, Json(serde_json::json!({ "detail": detail }))).into_response()
}

pub(crate) fn unavailable() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Catalog database unavailable",
    )
}

pub(crate) fn valid_mbid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

#[derive(Default, Deserialize)]
struct RawPage {
    limit: Option<String>,
    after: Option<String>,
}

struct PageRequest {
    limit: usize,
    after: Option<String>,
}

fn parse_page(raw: RawPage) -> Result<PageRequest, ()> {
    let limit = match raw.limit {
        None => 100,
        Some(value) => {
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(());
            }
            value.parse::<usize>().map_err(|_| ())?
        }
    };
    if !(1..=100).contains(&limit) || raw.after.as_deref().is_some_and(|id| !valid_mbid(id)) {
        return Err(());
    }
    Ok(PageRequest {
        limit,
        after: raw.after,
    })
}

#[derive(Clone, Copy)]
enum BridgeKind {
    Albums,
    Recordings,
}

impl BridgeKind {
    fn parent(self) -> &'static str {
        match self {
            Self::Albums => "artist",
            Self::Recordings => "album",
        }
    }
    fn child(self) -> &'static str {
        match self {
            Self::Albums => "album",
            Self::Recordings => "song",
        }
    }
    fn url_kind(self) -> &'static str {
        match self {
            Self::Albums => "release-group",
            Self::Recordings => "recording",
        }
    }
}

fn key(kind: &str, id: &str) -> String {
    format!("musicbrainz:global:{kind}:{id}")
}

async fn albums(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<RawPage>, QueryRejection>,
) -> Response {
    records(state, path, query, BridgeKind::Albums).await
}

async fn recordings(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<RawPage>, QueryRejection>,
) -> Response {
    records(state, path, query, BridgeKind::Recordings).await
}

async fn records(
    state: AppState,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<RawPage>, QueryRejection>,
    kind: BridgeKind,
) -> Response {
    let (Ok(Path(id)), Ok(Query(raw))) = (path, query) else {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid request");
    };
    let Ok(page) = parse_page(raw) else {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid pagination");
    };
    if !valid_mbid(&id) {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid MusicBrainz identifier",
        );
    }
    let Ok(_permit) = state.search_slots.clone().try_acquire_owned() else {
        let mut response = error(StatusCode::SERVICE_UNAVAILABLE, "Bridge capacity reached");
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return response;
    };
    let Some(pool) = state.database else {
        return unavailable();
    };
    match database_page(&pool, &id, &page, kind).await {
        Ok(Some(result)) => Json(result).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "Catalog entity not found"),
        Err(_) => unavailable(),
    }
}

#[derive(Debug)]
struct Entry {
    key: String,
    country: String,
    id: String,
    title: String,
    artist: String,
    url: String,
}

#[derive(Debug, Serialize)]
struct Item {
    id: String,
    title: String,
    artist: String,
    url: String,
}

#[derive(Debug, Serialize)]
struct Page {
    items: Vec<Item>,
    next_cursor: Option<String>,
}

// Match JavaScript String.trim and length, which the bridge client applies via Zod.
fn client_text(value: &str) -> Result<String, ()> {
    let trimmed = value.trim_matches(|c| {
        matches!(c, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}'
            | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}'
            | '\u{205f}' | '\u{3000}' | '\u{feff}')
    });
    let length = trimmed.encode_utf16().count();
    if !(1..=1000).contains(&length) {
        return Err(());
    }
    Ok(trimmed.to_owned())
}

fn build_page(rows: Vec<Entry>, request: &PageRequest, kind: BridgeKind) -> Result<Page, ()> {
    let has_more = rows.len() > request.limit;
    let mut items = Vec::with_capacity(rows.len());
    let mut previous = request.after.as_deref().unwrap_or("").to_owned();
    for row in rows {
        if !valid_mbid(&row.id)
            || row.id <= previous
            || row.country != "global"
            || row.key != key(kind.child(), &row.id)
            || row.url != format!("https://musicbrainz.org/{}/{}", kind.url_kind(), row.id)
        {
            return Err(());
        }
        previous = row.id.clone();
        items.push(Item {
            id: row.id,
            title: client_text(&row.title)?,
            artist: client_text(&row.artist)?,
            url: row.url,
        });
    }
    items.truncate(request.limit);
    let next_cursor = if has_more {
        Some(items.last().ok_or(())?.id.clone())
    } else {
        None
    };
    let page = Page { items, next_cursor };
    if serde_json::to_vec(&page).map_err(|_| ())?.len() > MAX_PAGE_BYTES {
        return Err(());
    }
    Ok(page)
}

async fn database_page(
    pool: &PgPool,
    id: &str,
    page: &PageRequest,
    kind: BridgeKind,
) -> Result<Option<Page>, ()> {
    let mut transaction = pool.begin().await.map_err(|_| ())?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *transaction)
        .await
        .map_err(|_| ())?;
    sqlx::query("SET LOCAL statement_timeout = '2000ms'")
        .execute(&mut *transaction)
        .await
        .map_err(|_| ())?;
    let parent = key(kind.parent(), id);
    let found = sqlx::query(
        "SELECT 1 FROM entities WHERE key = $1 AND source = 'musicbrainz' \
         AND origin = 'musicbrainz' AND country = 'global' AND kind = $2 AND provider_id = $3",
    )
    .bind(&parent)
    .bind(kind.parent())
    .bind(id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|_| ())?
    .is_some();
    if !found {
        transaction.commit().await.map_err(|_| ())?;
        return Ok(None);
    }
    let cursor = page
        .after
        .as_deref()
        .map(|after| key(kind.child(), after))
        .unwrap_or_default();
    // Bound fields before transferring them from PostgreSQL; NULL means invalid data.
    let rows = sqlx::query(
        r#"SELECT CASE WHEN octet_length(e.key) <= 100 THEN e.key END AS key,
                  CASE WHEN octet_length(e.country) <= 10 THEN e.country END AS country,
                  CASE WHEN octet_length(e.provider_id) <= 36 THEN e.provider_id END AS id,
                  CASE WHEN octet_length(e.title) <= 4000 THEN e.title END AS title,
                  CASE WHEN octet_length(e.artist) <= 4000 THEN e.artist END AS artist,
                  CASE WHEN octet_length(e.url) <= 200 THEN e.url END AS url
             FROM edges ed JOIN entities e ON e.key = ed.source
            WHERE ed.target = $1 AND ed.relation = $2 AND e.source = 'musicbrainz'
              AND e.origin = 'musicbrainz' AND e.kind = $3 AND e.key COLLATE "C" > $4 COLLATE "C"
            ORDER BY e.key COLLATE "C" LIMIT $5"#,
    )
    .bind(parent)
    .bind(kind.parent())
    .bind(kind.child())
    .bind(cursor)
    .bind((page.limit + 1) as i64)
    .fetch_all(&mut *transaction)
    .await
    .map_err(|_| ())?;
    let entries = rows
        .into_iter()
        .map(|row| {
            Ok(Entry {
                key: row.try_get("key").map_err(|_| ())?,
                country: row.try_get("country").map_err(|_| ())?,
                id: row.try_get("id").map_err(|_| ())?,
                title: row.try_get("title").map_err(|_| ())?,
                artist: row.try_get("artist").map_err(|_| ())?,
                url: row.try_get("url").map_err(|_| ())?,
            })
        })
        .collect::<Result<Vec<_>, ()>>()?;
    let result = build_page(entries, page, kind)?;
    transaction.commit().await.map_err(|_| ())?;
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    const TOKEN: &str = "fixture-token-not-a-real-secret-1234567890";
    const FIRST: &str = "00000000-0000-4000-8000-000000000001";
    const SECOND: &str = "00000000-0000-4000-8000-000000000002";

    fn entry(kind: BridgeKind, id: &str) -> Entry {
        Entry {
            key: key(kind.child(), id),
            country: "global".into(),
            id: id.into(),
            title: " Title ".into(),
            artist: " Artist ".into(),
            url: format!("https://musicbrainz.org/{}/{id}", kind.url_kind()),
        }
    }

    async fn request(uri: &str, headers: &[(&str, &str)], state: AppState) -> Response {
        let mut builder = Request::builder().uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        router(TOKEN.into())
            .with_state(state)
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    fn state() -> AppState {
        AppState::new(None).unwrap()
    }

    #[test]
    fn token_and_uuid_are_strict() {
        assert!(validate_token(&"!".repeat(32)));
        assert!(validate_token(&"~".repeat(256)));
        for value in [
            "x".repeat(31),
            "x".repeat(257),
            format!("{} ", "x".repeat(31)),
            format!("{}é", "x".repeat(31)),
        ] {
            assert!(!validate_token(&value));
        }
        assert!(valid_mbid(FIRST));
        for value in [
            "00000000-0000-4000-8000-00000000000A",
            "00000000000040008000000000000001",
            "00000000-0000-4000-8000-00000000000g",
            "",
        ] {
            assert!(!valid_mbid(value));
        }
    }

    #[test]
    fn pagination_validation() {
        assert_eq!(parse_page(RawPage::default()).unwrap().limit, 100);
        for limit in [
            "",
            "0",
            "101",
            "-1",
            "+1",
            "1.5",
            "999999999999999999999999",
        ] {
            assert!(parse_page(RawPage {
                limit: Some(limit.into()),
                after: None
            })
            .is_err());
        }
        assert!(parse_page(RawPage {
            limit: Some("1".into()),
            after: Some(FIRST.into())
        })
        .is_ok());
        assert!(parse_page(RawPage {
            limit: None,
            after: Some(String::new())
        })
        .is_err());
        assert!(parse_page(RawPage {
            limit: None,
            after: Some(FIRST.to_uppercase().replace("4000", "4A00"))
        })
        .is_err());
    }

    #[test]
    fn page_checks_identity_order_content_and_cursor() {
        let request = PageRequest {
            limit: 1,
            after: None,
        };
        let page = build_page(
            vec![
                entry(BridgeKind::Albums, FIRST),
                entry(BridgeKind::Albums, SECOND),
            ],
            &request,
            BridgeKind::Albums,
        )
        .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].title, "Title");
        assert_eq!(page.next_cursor.as_deref(), Some(FIRST));
        let page = build_page(
            vec![entry(BridgeKind::Albums, SECOND)],
            &PageRequest {
                limit: 1,
                after: Some(FIRST.into()),
            },
            BridgeKind::Albums,
        )
        .unwrap();
        assert!(page.next_cursor.is_none());
        assert!(build_page(
            vec![
                entry(BridgeKind::Albums, FIRST),
                entry(BridgeKind::Albums, FIRST)
            ],
            &request,
            BridgeKind::Albums
        )
        .is_err());
        assert!(build_page(
            vec![entry(BridgeKind::Albums, FIRST)],
            &PageRequest {
                limit: 1,
                after: Some(FIRST.into())
            },
            BridgeKind::Albums
        )
        .is_err());
        let mut bad = entry(BridgeKind::Recordings, FIRST);
        bad.url = format!("https://musicbrainz.org/release-group/{FIRST}");
        assert!(build_page(vec![bad], &request, BridgeKind::Recordings).is_err());
        let mut bad = entry(BridgeKind::Albums, FIRST);
        bad.key = key("album", SECOND);
        assert!(build_page(vec![bad], &request, BridgeKind::Albums).is_err());
        let mut bad = entry(BridgeKind::Albums, SECOND);
        bad.artist = " ".into();
        assert!(build_page(
            vec![entry(BridgeKind::Albums, FIRST), bad],
            &request,
            BridgeKind::Albums
        )
        .is_err());
    }

    #[test]
    fn page_enforces_client_string_and_body_limits() {
        assert_eq!(client_text("\u{feff}title\u{a0}").unwrap(), "title");
        assert!(client_text(&"😀".repeat(500)).is_ok());
        assert!(client_text(&"😀".repeat(501)).is_err());
        assert!(client_text(" \u{feff} ").is_err());
        let entries = (0..100)
            .map(|i| {
                let id = format!("00000000-0000-4000-8000-{i:012x}");
                let mut item = entry(BridgeKind::Albums, &id);
                item.title = "\u{0001}".repeat(1000);
                item.artist = "\u{0001}".repeat(1000);
                item
            })
            .collect();
        assert!(build_page(
            entries,
            &PageRequest {
                limit: 100,
                after: None
            },
            BridgeKind::Albums
        )
        .is_err());
    }

    #[tokio::test]
    async fn authorization_requires_exactly_one_exact_header_and_never_caches() {
        let uri = format!("/v1/artists/{FIRST}/albums");
        for headers in [
            vec![],
            vec![("authorization", "Bearer wrong")],
            vec![(
                "authorization",
                "bearer fixture-token-not-a-real-secret-1234567890",
            )],
            vec![
                (
                    "authorization",
                    "Bearer fixture-token-not-a-real-secret-1234567890",
                ),
                (
                    "authorization",
                    "Bearer fixture-token-not-a-real-secret-1234567890",
                ),
            ],
        ] {
            let response = request(&uri, &headers, state()).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            assert_eq!(
                response.headers()[header::X_CONTENT_TYPE_OPTIONS],
                "nosniff"
            );
        }
        let response = request(
            &uri,
            &[(
                "authorization",
                "Bearer fixture-token-not-a-real-secret-1234567890",
            )],
            state(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn priority_write_route_is_not_exposed() {
        let response = router(TOKEN.into())
            .with_state(state())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/priority/artists")
                    .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"add":["00000000-0000-4000-8000-000000000001"]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn direct_priority_validates_before_database_access() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(100))
            .connect_lazy("postgres://unused@127.0.0.1:1/unused")
            .unwrap();
        let id = FIRST.to_owned();
        for (add, remove) in [
            (vec![], vec![]),
            (vec!["invalid".into()], vec![]),
            (vec!["00000000-0000-4000-8000-00000000000A".into()], vec![]),
            (vec![id.clone(), id.clone()], vec![]),
            (vec![id.clone()], vec![id.clone()]),
            (
                (0..101)
                    .map(|n| format!("00000000-0000-4000-8000-{n:012x}"))
                    .collect(),
                vec![],
            ),
        ] {
            assert_eq!(
                update_priorities(&pool, &add, &remove).await,
                Err(PriorityError::InvalidBatch)
            );
        }
        assert_eq!(
            update_priorities(&pool, &[id], &[]).await,
            Err(PriorityError::Unavailable)
        );
    }

    #[tokio::test]
    async fn invalid_requests_fail_before_database_and_capacity_is_bounded() {
        let auth = &[(
            "authorization",
            "Bearer fixture-token-not-a-real-secret-1234567890",
        )];
        for uri in [
            "/v1/artists/invalid/albums".to_owned(),
            format!("/v1/albums/{FIRST}/recordings?after=invalid"),
            format!("/v1/albums/{FIRST}/recordings?after="),
            format!("/v1/artists/{FIRST}/albums?limit=0"),
            format!("/v1/artists/{FIRST}/albums?limit=101"),
            format!("/v1/artists/{FIRST}/albums?limit=1&limit=2"),
        ] {
            let response = request(&uri, auth, state()).await;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{uri}");
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
        let state = state();
        let _permits = state
            .search_slots
            .clone()
            .acquire_many_owned(state.search_slots.available_permits() as u32)
            .await
            .unwrap();
        let response = request(&format!("/v1/artists/{FIRST}/albums"), auth, state).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    }

    #[tokio::test]
    async fn merging_does_not_authenticate_unrelated_routes() {
        let app = Router::new()
            .route("/healthz", get(|| async { "ok" }))
            .merge(router(TOKEN.into()))
            .with_state(state());
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/v1/artists/{FIRST}/albums"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }
}
