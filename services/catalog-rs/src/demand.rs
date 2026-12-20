use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use icu_casemap::CaseMapper;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction};
use subtle::ConstantTimeEq;
use tokio::sync::{Mutex, Semaphore};
use unicode_normalization::{char::canonical_combining_class, UnicodeNormalization};
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

use super::AppState;

#[derive(Clone)]
struct Gate {
    token: Arc<Vec<u8>>,
    calls: Arc<Mutex<VecDeque<Instant>>>,
    slots: Arc<Semaphore>,
}

pub(crate) fn router(token: String) -> Router<AppState> {
    let gate = Gate {
        token: Arc::new(format!("Bearer {token}").into_bytes()),
        calls: Arc::new(Mutex::new(VecDeque::new())),
        slots: Arc::new(Semaphore::new(1)),
    };
    Router::new()
        .route("/v1/demand", post(handle))
        .layer(DefaultBodyLimit::max(128 * 1024))
        .route_layer(middleware::from_fn_with_state(gate, guard))
}

fn error(status: StatusCode, detail: &'static str) -> Response {
    (status, Json(serde_json::json!({"detail": detail}))).into_response()
}

async fn guard(State(gate): State<Gate>, mut request: Request, next: Next) -> Response {
    let mut headers = request.headers().get_all(header::AUTHORIZATION).iter();
    if !matches!((headers.next(), headers.next()), (Some(value), None) if bool::from(value.as_bytes().ct_eq(gate.token.as_slice())))
    {
        return error(StatusCode::UNAUTHORIZED, "Invalid demand token");
    }
    let mut calls = gate.calls.lock().await;
    let now = Instant::now();
    while calls
        .front()
        .is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60))
    {
        calls.pop_front();
    }
    if calls.len() >= 120 {
        let mut response = error(StatusCode::TOO_MANY_REQUESTS, "Demand rate limit reached");
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
        return response;
    }
    calls.push_back(now);
    drop(calls);
    let Ok(permit) = gate.slots.clone().try_acquire_owned() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Demand capacity reached");
    };
    request.extensions_mut().insert(Arc::new(permit));
    next.run(request).await
}

#[derive(Deserialize)]
struct Batch {
    signals: Vec<Signal>,
}

#[derive(Deserialize)]
struct Signal {
    #[serde(rename = "type")]
    kind: SignalKind,
    query: Option<String>,
    title: Option<String>,
    artist: Option<String>,
    #[serde(default = "one")]
    count: u32,
}
fn one() -> u32 {
    1
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum SignalKind {
    Search,
    Artist,
    Album,
    Play,
    Recording,
}

fn whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}
fn spaced(s: &str) -> String {
    s.split(whitespace)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
fn searchable(parts: &[Option<&str>]) -> Option<String> {
    let text = parts
        .iter()
        .filter_map(|s| *s)
        .map(spaced)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let truncated: String = text.chars().take(200).collect();
    let result = CaseMapper::new().fold_string(&spaced(&truncated));
    ((2..=200).contains(&result.chars().count()) && !result.contains('\0')).then_some(result)
}
fn fold(s: &str) -> String {
    let plain: String = s
        .nfkd()
        .filter(|c| canonical_combining_class(*c) == 0)
        .filter(|c| {
            matches!(
                c.general_category_group(),
                GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number
            )
        })
        .collect();
    CaseMapper::new().fold_string(&plain)
}
fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}

#[derive(Clone)]
struct Job {
    task: &'static str,
    kind: &'static str,
    id: String,
    priority: f64,
    refresh: bool,
}
impl Job {
    fn entity(&self) -> Option<String> {
        (self.task != "mb-search").then(|| format!("musicbrainz:global:{}:{}", self.kind, self.id))
    }
    fn key(&self) -> String {
        match self.entity() {
            Some(entity) => format!("{}:{entity}:0", self.task),
            None => format!(
                "mb-search:global:song:{:x}",
                Sha256::digest(self.id.as_bytes())
            )[..54]
                .to_owned(),
        }
    }
}
fn add(jobs: &mut BTreeMap<String, Job>, job: Job) {
    jobs.entry(job.key())
        .and_modify(|old| {
            old.priority = old.priority.max(job.priority);
            old.refresh |= job.refresh;
        })
        .or_insert(job);
}
fn add_search(
    jobs: &mut BTreeMap<String, Job>,
    parts: &[Option<&str>],
    priority: f64,
    refresh: bool,
) {
    if let Some(id) = searchable(parts) {
        add(
            jobs,
            Job {
                task: "mb-search",
                kind: "song",
                id,
                priority,
                refresh,
            },
        );
    }
}

async fn matching(
    tx: &mut Transaction<'_, Postgres>,
    kind: &'static str,
    title: Option<&str>,
    artist: Option<&str>,
) -> Result<Vec<String>, ()> {
    let Some(title) = title else {
        return Ok(vec![]);
    };
    let wanted = fold(title);
    if wanted.is_empty() {
        return Ok(vec![]);
    }
    let credit = fold(artist.unwrap_or(""));
    let rows = sqlx::query(
        "SELECT key,provider_id,title,artist FROM entities WHERE source COLLATE \"C\"='musicbrainz' \
         AND origin COLLATE \"C\"='musicbrainz' AND country COLLATE \"C\"='global' AND kind COLLATE \"C\"=$2 \
         AND search@@plainto_tsquery('simple',$1) ORDER BY popularity DESC NULLS LAST,key LIMIT 40 FOR SHARE"
    ).bind(title).bind(kind).fetch_all(&mut **tx).await.map_err(|_| ())?;
    let mut result = Vec::new();
    for row in rows {
        let row_title: String = row.try_get("title").map_err(|_| ())?;
        let row_artist: String = row.try_get("artist").map_err(|_| ())?;
        let row_credit = fold(&row_artist);
        if fold(&row_title) != wanted
            || (!credit.is_empty()
                && (row_credit.is_empty()
                    || !(credit.contains(&row_credit) || row_credit.contains(&credit))))
        {
            continue;
        }
        let id: String = row.try_get("provider_id").map_err(|_| ())?;
        let key: String = row.try_get("key").map_err(|_| ())?;
        if !valid_id(&id) || key != format!("musicbrainz:global:{kind}:{id}") {
            return Err(());
        }
        result.push(id);
        if result.len() == 6 {
            break;
        }
    }
    Ok(result)
}
fn add_entity(
    jobs: &mut BTreeMap<String, Job>,
    kind: &'static str,
    id: String,
    priority: f64,
    refresh: bool,
) {
    add(
        jobs,
        Job {
            task: "mb-lookup",
            kind,
            id: id.clone(),
            priority,
            refresh,
        },
    );
    if kind == "artist" {
        for task in ["mb-albums", "mb-songs"] {
            add(
                jobs,
                Job {
                    task,
                    kind,
                    id: id.clone(),
                    priority,
                    refresh: false,
                },
            );
        }
    }
}

async fn handle(
    State(state): State<AppState>,
    body: Result<Json<Batch>, JsonRejection>,
) -> Response {
    let Ok(Json(batch)) = body else {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid request");
    };
    if !(1..=50).contains(&batch.signals.len())
        || batch.signals.iter().any(|s| {
            !(1..=1_000_000).contains(&s.count)
                || [&s.query, &s.title, &s.artist]
                    .into_iter()
                    .flatten()
                    .any(|v| v.is_empty() || v.chars().count() > 200 || v.contains('\0'))
        })
    {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid request");
    }
    if batch.signals.iter().any(|s| {
        let title = s.title.as_deref();
        let artist = s.artist.as_deref();
        match s.kind {
            SignalKind::Search => searchable(&[s.query.as_deref()]).is_none(),
            SignalKind::Artist => searchable(&[artist.or(title)]).is_none(),
            SignalKind::Play | SignalKind::Album => {
                title.is_none_or(|v| spaced(v).is_empty()) || searchable(&[title, artist]).is_none()
            }
            SignalKind::Recording => {
                title.is_none_or(|v| spaced(v).is_empty())
                    || artist.is_none_or(|v| spaced(v).is_empty())
                    || searchable(&[title, artist]).is_none()
            }
        }
    }) {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid signal");
    }
    let Some(pool) = state.write_database else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Metadata database unavailable",
        );
    };
    match tokio::time::timeout(Duration::from_secs(10), record(&pool, batch)).await {
        Ok(Ok(queued)) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({"queued": queued})),
        )
            .into_response(),
        _ => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Metadata database unavailable",
        ),
    }
}

async fn record(pool: &sqlx::PgPool, batch: Batch) -> Result<usize, ()> {
    let mut tx = pool.begin().await.map_err(|_| ())?;
    sqlx::query("SET LOCAL statement_timeout='5000ms'")
        .execute(&mut *tx)
        .await
        .map_err(|_| ())?;
    let mut jobs = BTreeMap::new();
    for signal in batch.signals {
        let title = signal.title.as_deref();
        let artist = signal.artist.as_deref();
        match signal.kind {
            SignalKind::Search => add_search(&mut jobs, &[signal.query.as_deref()], 95.0, false),
            SignalKind::Artist => {
                let name = artist.or(title);
                for id in matching(&mut tx, "artist", name, None).await? {
                    add_entity(&mut jobs, "artist", id, 90.0, false);
                }
                add_search(&mut jobs, &[name], 90.0, false);
            }
            SignalKind::Recording => {
                if title.is_some() && artist.is_some() && searchable(&[title, artist]).is_some() {
                    add_search(&mut jobs, &[title, artist], 100.0, true);
                    for id in matching(&mut tx, "song", title, artist).await? {
                        add_entity(&mut jobs, "song", id, 100.0, true);
                    }
                }
            }
            SignalKind::Play => {
                let priority = (75.0 + 5.0 * (1.0 + f64::from(signal.count)).log2()).min(90.0);
                add_search(&mut jobs, &[title, artist], priority, false);
                if artist.is_some() {
                    for id in matching(&mut tx, "artist", artist, None)
                        .await?
                        .into_iter()
                        .take(2)
                    {
                        add_entity(&mut jobs, "artist", id, priority - 5.0, false);
                    }
                }
            }
            SignalKind::Album => {
                for id in matching(&mut tx, "album", title, artist).await? {
                    add_entity(&mut jobs, "album", id, 90.0, false);
                }
                add_search(&mut jobs, &[title, artist], 90.0, false);
            }
        }
    }
    for (key, job) in &jobs {
        enqueue(&mut tx, key, job).await?;
    }
    if !jobs.is_empty() {
        let detail = format!("Listener demand prioritised {} crawl jobs", jobs.len());
        let id: i64 = sqlx::query_scalar("INSERT INTO activity(role,action,detail,amount) VALUES ('demand','prioritised',$1,$2) RETURNING id")
            .bind(detail).bind(jobs.len() as i32).fetch_one(&mut *tx).await.map_err(|_| ())?;
        sqlx::query("DELETE FROM activity WHERE id IN (SELECT id FROM activity WHERE id < $1 ORDER BY id LIMIT 1000)")
            .bind(id - 2000).execute(&mut *tx).await.map_err(|_| ())?;
    }
    tx.commit().await.map_err(|_| ())?;
    Ok(jobs.len())
}

async fn enqueue(tx: &mut Transaction<'_, Postgres>, key: &str, job: &Job) -> Result<(), ()> {
    let row = sqlx::query(
        r#"INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,priority,page,source,host,demand_priority)
           VALUES ($1,$2,$3,'global',$4,$5,$6,0,'musicbrainz','musicbrainz.org',$6)
           ON CONFLICT(key) DO UPDATE SET priority=greatest(jobs.priority,excluded.priority),
             demand_priority=greatest(jobs.demand_priority,excluded.demand_priority)
           WHERE jobs.key COLLATE "C"=excluded.key COLLATE "C"
             AND jobs.task COLLATE "C"=excluded.task COLLATE "C"
             AND jobs.entity_key COLLATE "C" IS NOT DISTINCT FROM excluded.entity_key COLLATE "C"
             AND jobs.country COLLATE "C"='global' AND jobs.kind COLLATE "C"=excluded.kind COLLATE "C"
             AND jobs.provider_id COLLATE "C"=excluded.provider_id COLLATE "C" AND jobs.page=0
             AND jobs.source COLLATE "C"='musicbrainz' AND jobs.host COLLATE "C"='musicbrainz.org'
             AND NOT jobs.dead AND jobs.attempts BETWEEN 0 AND 7
             AND (jobs.lease_until<=now() OR jobs.lease_token IS NOT NULL)
             AND jobs.priority>'-Infinity'::float8 AND jobs.priority<'Infinity'::float8
             AND jobs.demand_priority>'-Infinity'::float8 AND jobs.demand_priority<'Infinity'::float8
           RETURNING key"#)
        .bind(key).bind(job.task).bind(job.entity()).bind(job.kind).bind(&job.id).bind(job.priority)
        .fetch_optional(&mut **tx).await.map_err(|_| ())?;
    if row.is_none() {
        return Err(());
    }
    if job.refresh {
        let seconds = if job.task == "mb-search" {
            30 * 86400 - 3600
        } else {
            7 * 86400 - 3600
        };
        sqlx::query("UPDATE jobs SET due_at=now(),ready=true WHERE key=$1 AND NOT dead AND attempts=0 \
            AND last_error IS NULL AND lease_until<=now() AND due_at>now() AND due_at<=now()+make_interval(secs=>$2)")
            .bind(key).bind(seconds as f64).execute(&mut **tx).await.map_err(|_| ())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_unicode_matching_and_search_normalization() {
        assert_eq!(fold("  CAFÉ_İ Straße!  "), "cafeistrasse");
        assert_eq!(fold("ΟΣ  ς Σ"), "οσσσ");
        assert_eq!(fold("東京 ①"), "東京1");
        assert_eq!(
            searchable(&[Some("\u{1c} STRAẞE\t東京 \u{1f}")]).as_deref(),
            Some("strasse 東京")
        );
        assert_eq!(searchable(&[Some("ß")]).as_deref(), Some("ss"));
        assert!(searchable(&[Some(&"ß".repeat(101))]).is_none());
    }
}
