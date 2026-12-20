use super::*;
use std::{collections::HashMap, str::FromStr, time::Instant};

use axum::{
    body::{to_bytes, Body},
    extract::{Path, Query, State},
    http::{HeaderMap, Request},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::{
    sync::{oneshot, Mutex, Notify},
    task::JoinHandle,
};
use tower::ServiceExt;

const A: &str = "11111111-1111-4111-8111-111111111111";
const B: &str = "22222222-2222-4222-8222-222222222222";
const C: &str = "33333333-3333-4333-8333-333333333333";
const D: &str = "44444444-4444-4444-8444-444444444444";
const E: &str = "55555555-5555-4555-8555-555555555555";
const F: &str = "66666666-6666-4666-8666-666666666666";
const G: &str = "77777777-7777-4777-8777-777777777777";
const SPOTIFY_A: &str = "0123456789abcdefghijAB";
const SPOTIFY_B: &str = "1123456789abcdefghijAB";
const CHANNEL: &str = "UCabcdefghijklmnopqrstuv";

#[tokio::test]
#[ignore = "requires an isolated disposable PostgreSQL database"]
async fn selected_release_is_published_by_worker_and_read_by_hydration() {
    let fixture = crate::real_schema_tests::IsolatedMirrorDatabase::create().await;
    let options = fixture.options.clone();
    let mock = Mock::start().await;
    mock.state
        .reply_page(
            "release",
            B,
            0,
            Reply::Document(serde_json::json!({"releases":[{"id":D},{"id":C}]})),
        )
        .await;
    mock.state
        .reply_page(
            "recording",
            C,
            0,
            Reply::Document(serde_json::json!({
                "recording-count":2,"recording-offset":0,
                "recordings":[
                    {"id":E,"title":"First","artist-credit":[{"name":"Artist"}]},
                    {"id":F,"title":"Second","artist-credit":[{"name":"Artist"}]}
                ]
            })),
        )
        .await;
    let state_mock = mock.state.clone();
    let provider = mock.provider(Duration::from_secs(2));
    let outcome = tokio::spawn(async move {
        let pool = PgPoolOptions::new().max_connections(6).connect_with(options.clone()).await.unwrap();
        crate::bootstrap::migrate(&pool).await.unwrap();
        sqlx::raw_sql(r#"
            CREATE SCHEMA musicbrainz;
            CREATE TABLE musicbrainz.replication_control(id int,current_schema_sequence int,current_replication_sequence int);
            CREATE TABLE musicbrainz.release_group(id int,gid uuid);
            CREATE TABLE musicbrainz.release(id int,gid uuid,release_group int);
            CREATE TABLE musicbrainz.medium(id int,gid uuid,release int,position int,track_count int);
            CREATE TABLE musicbrainz.recording(id int,gid uuid);
            CREATE TABLE musicbrainz.artist_credit(id int,name text);
            CREATE TABLE musicbrainz.track(id int,gid uuid,medium int,recording int,position int,
                is_data_track bool,name text,number text,artist_credit int,length int);
            INSERT INTO musicbrainz.replication_control VALUES (1,31,42);
            INSERT INTO musicbrainz.release_group VALUES (1,'22222222-2222-4222-8222-222222222222');
            INSERT INTO musicbrainz.release VALUES (1,'33333333-3333-4333-8333-333333333333',1);
            INSERT INTO musicbrainz.medium VALUES (1,'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',1,1,2);
            INSERT INTO musicbrainz.recording VALUES
                (1,'55555555-5555-4555-8555-555555555555'),(2,'66666666-6666-4666-8666-666666666666');
            INSERT INTO musicbrainz.artist_credit VALUES (1,'Artist');
            INSERT INTO musicbrainz.track VALUES
                (1,'88888888-8888-4888-8888-888888888888',1,1,1,false,'First','1',1,120001),
                (2,'99999999-9999-4999-8999-999999999999',1,2,2,false,'Second','2',1,NULL);
            ALTER TABLE musicbrainz.release ADD COLUMN name text DEFAULT 'Release title',
                ADD COLUMN artist_credit int DEFAULT 1;
            ALTER TABLE musicbrainz.artist_credit ADD COLUMN artist_count smallint DEFAULT 1;
            CREATE TABLE musicbrainz.artist(id int,gid uuid);
            CREATE TABLE musicbrainz.artist_credit_name(artist_credit int,position smallint,artist int);
            INSERT INTO musicbrainz.artist VALUES (1,'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaac');
            INSERT INTO musicbrainz.artist_credit_name VALUES (1,0,1);
            INSERT INTO entities(key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
            VALUES ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222',
                'musicbrainz','musicbrainz',1,'global','album','22222222-2222-4222-8222-222222222222',
                'Album','Artist','Album',ARRAY[]::text[],
                'https://musicbrainz.org/release-group/22222222-2222-4222-8222-222222222222','Album');
            INSERT INTO host_budgets(host) VALUES ('musicbrainz.org') ON CONFLICT DO NOTHING;
        "#).execute(&pool).await.unwrap();
        let read = PgPoolOptions::new().max_connections(2)
            .connect_with(options.clone().options([("default_transaction_read_only","on")])).await.unwrap();
        let mirror = PgPoolOptions::new().max_connections(1)
            .connect_with(options.options([("default_transaction_read_only","on")])).await.unwrap();
        let mut state = AppState::new(None).unwrap();
        state.database = Some(read.clone());
        state.write_database = Some(pool.clone());
        state.musicbrainz = Some(provider);
        let mut worker = test_worker(&state, 10_000_000);
        worker.mirror = Some(mirror.clone());
        worker.interval = 30.0;
        let album = format!("musicbrainz:global:album:{B}");
        let listing = job(&pool,"mb-releases",&album,"musicbrainz","musicbrainz.org","global","album",B,0,true).await;
        set_lane(&pool, 1).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        assert_eq!(claimed.key, listing);
        worker.process(&claimed).await.unwrap();
        let selected: Uuid = sqlx::query_scalar("SELECT release_id FROM catalog_rs_tracklist_selection WHERE release_group_id=$1")
            .bind(Uuid::parse_str(B).unwrap()).fetch_one(&pool).await.unwrap();
        assert_eq!(selected.to_string(), C);
        set_lane(&pool, 1).await;
        let release = worker.claim().await.unwrap().unwrap();
        assert_eq!(release.id, C);
        sqlx::query("UPDATE jobs SET lease_token=$2 WHERE key=$1").bind(&release.key).bind(Uuid::new_v4()).execute(&pool).await.unwrap();
        assert_eq!(worker.publish_tracklist(&release).await.unwrap(),Some(false));
        sqlx::query("UPDATE jobs SET lease_token=$2 WHERE key=$1").bind(&release.key).bind(release.token).execute(&pool).await.unwrap();
        sqlx::query("UPDATE source_controls SET paused=true WHERE source='musicbrainz'").execute(&pool).await.unwrap();
        assert_eq!(worker.publish_tracklist(&release).await.unwrap(),Some(false));
        sqlx::query("UPDATE source_controls SET paused=false WHERE source='musicbrainz'").execute(&pool).await.unwrap();
        sqlx::query("UPDATE catalog_rs_tracklist_selection SET release_id=$2 WHERE release_group_id=$1")
            .bind(Uuid::parse_str(B).unwrap()).bind(Uuid::parse_str(D).unwrap()).execute(&pool).await.unwrap();
        assert_eq!(worker.publish_tracklist(&release).await.unwrap(),None);
        sqlx::query("UPDATE catalog_rs_tracklist_selection SET release_id=$2 WHERE release_group_id=$1")
            .bind(Uuid::parse_str(B).unwrap()).bind(Uuid::parse_str(C).unwrap()).execute(&pool).await.unwrap();
        assert!(crate::mirror_snapshot::read(&read,Uuid::parse_str(B).unwrap()).await.unwrap().is_none());
        worker.process(&release).await.unwrap();
        let snapshot = crate::mirror_snapshot::read(&read, Uuid::parse_str(B).unwrap()).await.unwrap().unwrap();
        assert_eq!(snapshot.release.release_id().to_string(), C);
        let token = "synthetic-hydration-token-1234567890";
        let app = crate::app_with_tokens(state.clone(), None, Some(token.into())).unwrap();
        let response = app.clone().oneshot(Request::builder().method("POST").uri("/v1/albums/hydrate")
            .header("content-type","application/json").header("authorization",format!("Bearer {token}"))
            .body(Body::from(format!(r#"{{"keys":["{album}"]}}"#))).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&to_bytes(response.into_body(),1_000_000).await.unwrap()).unwrap();
        assert_eq!(body["albums"][0]["status"],"complete");
        assert_eq!(body["albums"][0]["release_id"],C);
        assert_eq!(body["albums"][0]["tracks"][0]["track_id"],"88888888-8888-4888-8888-888888888888");
        assert_eq!(body["albums"][0]["tracks"][1]["provider_id"],F);
        assert_eq!(state_mock.count_resource("release",B).await,1);
        assert_eq!(state_mock.count_resource("recording",C).await,1);

        state_mock.reply_page("release",B,0,Reply::Document(serde_json::json!({"releases":[{"id":D}]}))).await;
        sqlx::query("UPDATE jobs SET due_at=now(),ready=true,priority=100 WHERE key=$1").bind(&listing).execute(&pool).await.unwrap();
        set_lane(&pool,1).await;
        let changed = worker.claim().await.unwrap().unwrap();
        assert_eq!(changed.key,listing);
        worker.process(&changed).await.unwrap();
        assert!(crate::mirror_snapshot::read(&read,Uuid::parse_str(B).unwrap()).await.unwrap().is_none());
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM catalog_rs_mirror_generations")
            .fetch_one(&pool).await.unwrap(),1);
        set_lane(&pool,1).await;
        let other = worker.claim().await.unwrap().unwrap();
        assert_eq!(other.id,D);
        worker.process(&other).await.unwrap();
        assert!(crate::mirror_snapshot::read(&read,Uuid::parse_str(B).unwrap()).await.unwrap().is_none());
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM catalog_rs_mirror_generations")
            .fetch_one(&pool).await.unwrap(),1);
        let pending: bool = sqlx::query_scalar("SELECT retry_pending FROM catalog_rs_tracklist_selection WHERE release_group_id=$1")
            .bind(Uuid::parse_str(B).unwrap()).fetch_one(&pool).await.unwrap();
        assert!(pending);
        let other_key = format!("mb-release:{album}:{D}:0");
        sqlx::query("UPDATE jobs SET due_at=now(),ready=true WHERE key=$1").bind(&other_key).execute(&pool).await.unwrap();
        set_lane(&pool,1).await;
        let retry = worker.claim().await.unwrap().unwrap();
        assert_eq!(retry.key,other_key);
        assert!(worker.is_mirror_retry(&retry).await.unwrap());
        sqlx::query("UPDATE source_controls SET paused=true WHERE source='musicbrainz'").execute(&pool).await.unwrap();
        worker.finish_mirror_retry(&retry, true).await.unwrap();
        assert_eq!(sqlx::query_scalar::<_,Option<Uuid>>("SELECT lease_token FROM jobs WHERE key=$1")
            .bind(&other_key).fetch_one(&pool).await.unwrap(),None);
        assert!(sqlx::query_scalar::<_,bool>("SELECT retry_pending FROM catalog_rs_tracklist_selection WHERE release_group_id=$1")
            .bind(Uuid::parse_str(B).unwrap()).fetch_one(&pool).await.unwrap());
        sqlx::query("UPDATE source_controls SET paused=false WHERE source='musicbrainz'").execute(&pool).await.unwrap();
        sqlx::query("UPDATE jobs SET due_at=now(),ready=true WHERE key=$1").bind(&other_key).execute(&pool).await.unwrap();
        set_lane(&pool,1).await;
        let retry = worker.claim().await.unwrap().unwrap();
        assert_eq!(retry.key,other_key);
        sqlx::query("UPDATE catalog_rs_tracklist_selection SET release_id=$2 WHERE release_group_id=$1")
            .bind(Uuid::parse_str(B).unwrap()).bind(Uuid::parse_str(C).unwrap()).execute(&pool).await.unwrap();
        assert!(!worker.is_mirror_retry(&retry).await.unwrap());
        worker.finish_mirror_retry(&retry, true).await.unwrap();
        assert_eq!(sqlx::query_scalar::<_,Option<Uuid>>("SELECT lease_token FROM jobs WHERE key=$1")
            .bind(&other_key).fetch_one(&pool).await.unwrap(),Some(retry.token));
        sqlx::query("UPDATE catalog_rs_tracklist_selection SET release_id=$2 WHERE release_group_id=$1")
            .bind(Uuid::parse_str(B).unwrap()).bind(Uuid::parse_str(D).unwrap()).execute(&pool).await.unwrap();
        let changed_revision: i64 = sqlx::query_scalar("UPDATE entities SET revision=revision+1 WHERE key=$1 RETURNING revision")
            .bind(&album).fetch_one(&pool).await.unwrap();
        assert!(!worker.is_mirror_retry(&retry).await.unwrap());
        worker.finish_mirror_retry(&retry, true).await.unwrap();
        assert_eq!(sqlx::query_scalar::<_,Option<Uuid>>("SELECT lease_token FROM jobs WHERE key=$1")
            .bind(&other_key).fetch_one(&pool).await.unwrap(),Some(retry.token));
        sqlx::query("UPDATE entities SET revision=$2 WHERE key=$1").bind(&album).bind(changed_revision-1).execute(&pool).await.unwrap();
        sqlx::query("UPDATE jobs SET lease_until='-infinity' WHERE key=$1").bind(&other_key).execute(&pool).await.unwrap();
        worker.finish_mirror_retry(&retry, true).await.unwrap();
        assert_eq!(sqlx::query_scalar::<_,Option<Uuid>>("SELECT lease_token FROM jobs WHERE key=$1")
            .bind(&other_key).fetch_one(&pool).await.unwrap(),Some(retry.token));
        sqlx::query("UPDATE jobs SET lease_until=clock_timestamp()+interval '10 minutes' WHERE key=$1").bind(&other_key).execute(&pool).await.unwrap();
        worker.process(&retry).await.unwrap();
        assert_eq!(state_mock.count_resource("recording",D).await,1);
        let attempts: i32 = sqlx::query_scalar("SELECT retry_attempts FROM catalog_rs_tracklist_selection WHERE release_group_id=$1")
            .bind(Uuid::parse_str(B).unwrap()).fetch_one(&pool).await.unwrap();
        assert_eq!(attempts,1);
        sqlx::raw_sql(r#"
            UPDATE musicbrainz.replication_control SET current_replication_sequence=43;
            INSERT INTO musicbrainz.release VALUES (2,'44444444-4444-4444-8444-444444444444',1);
            INSERT INTO musicbrainz.medium VALUES (2,'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',2,1,1);
            INSERT INTO musicbrainz.track VALUES
              (3,'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaab',2,1,1,false,'First','1',1,120001);
        "#).execute(&pool).await.unwrap();
        sqlx::query("UPDATE jobs SET due_at=now(),ready=true WHERE key=$1").bind(&other_key).execute(&pool).await.unwrap();
        set_lane(&pool,1).await;
        let retry = worker.claim().await.unwrap().unwrap();
        assert_eq!(retry.key,other_key);
        worker.process(&retry).await.unwrap();
        assert_eq!(state_mock.count_resource("recording",D).await,1);
        let snapshot = crate::mirror_snapshot::read(&read,Uuid::parse_str(B).unwrap()).await.unwrap().unwrap();
        assert_eq!(snapshot.release.release_id().to_string(),D);
        let pending: bool = sqlx::query_scalar("SELECT retry_pending FROM catalog_rs_tracklist_selection WHERE release_group_id=$1")
            .bind(Uuid::parse_str(B).unwrap()).fetch_one(&pool).await.unwrap();
        assert!(!pending);
        mirror.close().await;
        read.close().await;
        pool.close().await;
    }).await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[derive(Clone)]
enum Reply {
    Artist(&'static str),
    Document(Value),
    WrongId,
    Status(StatusCode, &'static str),
    NonJson,
    Oversized,
    Slow,
    Hold(Arc<Notify>, Arc<Notify>),
    HeldDocument(Arc<Notify>, Arc<Notify>, Value),
}

#[derive(Clone, Debug)]
struct Seen {
    id: String,
    resource: &'static str,
    fmt: Option<String>,
    inc: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
    user_agent: String,
    accept: String,
}

#[derive(Clone, Default)]
struct MockState {
    replies: Arc<Mutex<HashMap<String, Reply>>>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl MockState {
    async fn reply(&self, id: &str, reply: Reply) {
        self.replies.lock().await.insert(id.to_owned(), reply);
    }

    async fn reply_page(&self, resource: &str, id: &str, offset: i32, reply: Reply) {
        self.reply(&format!("{resource}:{id}:{offset}"), reply)
            .await;
    }

    async fn reply_search(&self, query: &str, reply: Reply) {
        self.reply(&format!("search:{query}"), reply).await;
    }

    async fn reply_detail(&self, resource: &str, id: &str, reply: Reply) {
        self.reply(&format!("detail:{resource}:{id}"), reply).await;
    }

    async fn count(&self, id: &str) -> usize {
        self.seen
            .lock()
            .await
            .iter()
            .filter(|row| row.id == id)
            .count()
    }

    async fn count_resource(&self, resource: &str, id: &str) -> usize {
        self.seen
            .lock()
            .await
            .iter()
            .filter(|row| row.resource == resource && row.id == id)
            .count()
    }
}

async fn mock_artist(
    State(state): State<MockState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    state.seen.lock().await.push(Seen {
        id: id.clone(),
        resource: "artist",
        fmt: params.get("fmt").cloned(),
        inc: params.get("inc").cloned(),
        limit: params.get("limit").cloned(),
        offset: params.get("offset").cloned(),
        user_agent: headers
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned(),
        accept: headers
            .get(header::ACCEPT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned(),
    });
    let reply = state
        .replies
        .lock()
        .await
        .get(&id)
        .cloned()
        .unwrap_or(Reply::Artist("Fixture Artist"));
    let name = match reply {
        Reply::Artist(name) => name,
        Reply::Document(document) => return Json(document).into_response(),
        Reply::WrongId => {
            return Json(serde_json::json!({"id": F, "name": "Wrong identity"})).into_response();
        }
        Reply::Status(status, retry) => {
            return (status, [(header::RETRY_AFTER, retry)], "").into_response();
        }
        Reply::NonJson => return (StatusCode::OK, "not json").into_response(),
        Reply::Oversized => {
            return (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                "x".repeat(MAX_UPSTREAM_BYTES + 1),
            )
                .into_response();
        }
        Reply::Slow => {
            tokio::time::sleep(Duration::from_millis(300)).await;
            "Slow Artist"
        }
        Reply::Hold(started, release) => {
            started.notify_one();
            release.notified().await;
            "Drained Artist"
        }
        Reply::HeldDocument(started, release, document) => {
            started.notify_one();
            release.notified().await;
            return Json(document).into_response();
        }
    };
    Json(serde_json::json!({
        "id": id,
        "name": name,
        "genres": [{"name": "ambient"}, {"name": "ambient"}, {"name": "rock"}]
    }))
    .into_response()
}

async fn mock_page(
    State(state): State<MockState>,
    Path(resource): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let resource = match resource.as_str() {
        "release-group" => "release-group",
        "recording" => "recording",
        "release" => "release",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let search = params.get("query");
    let id = params
        .get("artist")
        .or_else(|| params.get("release-group"))
        .or_else(|| params.get("release"))
        .or(search)
        .cloned()
        .unwrap_or_default();
    let offset = params.get("offset").cloned().unwrap_or_default();
    state.seen.lock().await.push(Seen {
        id: id.clone(),
        resource,
        fmt: params.get("fmt").cloned(),
        inc: params.get("inc").cloned(),
        limit: params.get("limit").cloned(),
        offset: params.get("offset").cloned(),
        user_agent: headers
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned(),
        accept: headers
            .get(header::ACCEPT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned(),
    });
    let response_key = if search.is_some() {
        format!("search:{id}")
    } else {
        format!("{resource}:{id}:{offset}")
    };
    let reply = state.replies.lock().await.get(&response_key).cloned();
    match reply {
        Some(Reply::Document(document)) => Json(document).into_response(),
        Some(Reply::Status(status, retry)) => {
            (status, [(header::RETRY_AFTER, retry)], "").into_response()
        }
        Some(Reply::NonJson) => (StatusCode::OK, "not json").into_response(),
        Some(Reply::Oversized) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            "x".repeat(MAX_UPSTREAM_BYTES + 1),
        )
            .into_response(),
        Some(Reply::Slow) => {
            tokio::time::sleep(Duration::from_millis(300)).await;
            StatusCode::GATEWAY_TIMEOUT.into_response()
        }
        Some(Reply::Hold(started, release)) => {
            started.notify_one();
            release.notified().await;
            Json(serde_json::json!({"recording-count":0,"recordings":[]})).into_response()
        }
        Some(Reply::HeldDocument(started, release, document)) => {
            started.notify_one();
            release.notified().await;
            Json(document).into_response()
        }
        _ if resource == "release-group" => {
            Json(serde_json::json!({"release-group-count":0,"release-groups":[]})).into_response()
        }
        _ if resource == "release" => Json(serde_json::json!({"releases":[]})).into_response(),
        _ => Json(serde_json::json!({"recording-count":0,"recordings":[]})).into_response(),
    }
}

async fn mock_detail(
    State(state): State<MockState>,
    Path((resource, id)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let resource = match resource.as_str() {
        "release-group" => "release-group",
        "recording" => "recording",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    state.seen.lock().await.push(Seen {
        id: id.clone(),
        resource,
        fmt: params.get("fmt").cloned(),
        inc: params.get("inc").cloned(),
        limit: params.get("limit").cloned(),
        offset: params.get("offset").cloned(),
        user_agent: headers
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned(),
        accept: headers
            .get(header::ACCEPT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned(),
    });
    let reply = state
        .replies
        .lock()
        .await
        .get(&format!("detail:{resource}:{id}"))
        .cloned();
    match reply {
        Some(Reply::Document(document)) => Json(document).into_response(),
        Some(Reply::Status(status, retry)) => {
            (status, [(header::RETRY_AFTER, retry)], "").into_response()
        }
        Some(Reply::HeldDocument(started, release, document)) => {
            started.notify_one();
            release.notified().await;
            Json(document).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

struct Mock {
    state: MockState,
    base: String,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Mock {
    async fn start() -> Self {
        let state = MockState::default();
        let router = Router::new()
            .route("/ws/2/artist/{id}", get(mock_artist))
            .route("/ws/2/{resource}", get(mock_page))
            .route("/ws/2/{resource}/{id}", get(mock_detail))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, receiver) = oneshot::channel();
        let task = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = receiver.await;
                })
                .await
                .unwrap();
        });
        Self {
            state,
            base: format!("http://{address}/ws/2"),
            stop: Some(stop),
            task,
        }
    }

    fn provider(&self, timeout: Duration) -> Arc<MusicBrainz> {
        Arc::new(MusicBrainz {
            client: reqwest::Client::builder()
                .user_agent("MintCatalogFoundation/0.1 (operator@example.org)")
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .timeout(timeout)
                .build()
                .unwrap(),
            base: self.base.clone(),
            next: Mutex::new(Some(Instant::now())),
        })
    }

    async fn stop(mut self) {
        let _ = self.stop.take().unwrap().send(());
        if tokio::time::timeout(Duration::from_secs(2), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
            let _ = self.task.await;
        }
    }
}

struct Fixture {
    admin: PgPool,
    pool: PgPool,
    read: PgPool,
    schema: String,
}

impl Fixture {
    async fn new() -> Self {
        let url = std::env::var("MINT_CATALOG_RS_TEST_DATABASE_URL").expect("test database URL");
        let options = PgConnectOptions::from_str(&url).unwrap();
        assert_eq!(options.get_host(), "127.0.0.1");
        crate::real_schema_tests::assert_fixture_database(options.get_database());
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await
            .unwrap();
        let schema = format!("mint_catalog_rs_worker_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let pool = PgPoolOptions::new()
            .max_connections(6)
            .connect_with(options.clone().options([("search_path", schema.as_str())]))
            .await
            .unwrap();
        sqlx::raw_sql(crate::real_schema_tests::BASELINE)
            .execute(&pool)
            .await
            .unwrap();
        let read = PgPoolOptions::new()
            .max_connections(2)
            .connect_with(options.options([
                ("search_path", schema.as_str()),
                ("default_transaction_read_only", "on"),
            ]))
            .await
            .unwrap();
        Self {
            admin,
            pool,
            read,
            schema,
        }
    }

    fn state(&self, provider: Option<Arc<MusicBrainz>>) -> AppState {
        let mut state = AppState::new(None).unwrap();
        state.database = Some(self.read.clone());
        state.write_database = Some(self.pool.clone());
        state.musicbrainz = provider;
        state
    }

    async fn cleanup(self) {
        self.read.close().await;
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
        self.admin.close().await;
    }
}

fn router(state: AppState) -> Router {
    crate::app_with_bridge(state, Some("t".repeat(40))).unwrap()
}

fn test_worker(state: &AppState, limit: i64) -> ArtistWorker {
    ArtistWorker::new(
        state,
        Some("operator@example.org"),
        limit,
        1.0,
        Some(""),
        Some("false"),
    )
    .unwrap()
}

async fn priority(pool: &PgPool, id: &str) -> (StatusCode, Value) {
    match crate::update_priorities(pool, &[id.to_owned()], &[]).await {
        Ok(result) => (StatusCode::OK, serde_json::to_value(result).unwrap()),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, Value::Null),
    }
}

async fn entity(
    pool: &PgPool,
    source: &str,
    origin: &str,
    country: &str,
    kind: &str,
    id: &str,
) -> String {
    let key = format!("{source}:{country}:{kind}:{id}");
    sqlx::query(
        "INSERT INTO entities \
         (key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document) \
         VALUES ($1,$2,$3,1,$4,$5,$6,'Fixture','Fixture','',ARRAY[]::text[], \
                 'https://example.invalid/fixture','artist | Fixture | Fixture')",
    )
    .bind(&key)
    .bind(source)
    .bind(origin)
    .bind(country)
    .bind(kind)
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    key
}

#[allow(clippy::too_many_arguments)]
async fn job(
    pool: &PgPool,
    task: &str,
    entity: &str,
    source: &str,
    host: &str,
    country: &str,
    kind: &str,
    id: &str,
    page: i32,
    due: bool,
) -> String {
    let key = format!("{task}:{entity}:{page}");
    sqlx::query(
        "INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,priority,due_at,ready) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,0, \
                 CASE WHEN $10 THEN clock_timestamp() ELSE clock_timestamp()+interval '1 day' END,$10)",
    )
    .bind(&key)
    .bind(task)
    .bind(entity)
    .bind(country)
    .bind(kind)
    .bind(id)
    .bind(page)
    .bind(source)
    .bind(host)
    .bind(due)
    .execute(pool)
    .await
    .unwrap();
    key
}

async fn set_lane(pool: &PgPool, lane: i64) {
    sqlx::query(
        "UPDATE host_budgets SET next_at='-infinity',crawl_sequence=$1 WHERE host='musicbrainz.org'",
    )
    .bind(lane)
    .execute(pool)
    .await
    .unwrap();
}

async fn wait_for<F, Fut>(mut predicate: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    tokio::time::timeout(Duration::from_secs(8), async {
        while !predicate().await {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("fixture did not reach the expected state");
}

#[test]
fn configuration_and_artist_metadata_are_strict_and_bounded() {
    assert!(!worker_enabled(None).unwrap());
    assert!(worker_enabled(Some("true")).unwrap());
    assert!(worker_enabled(Some("yes")).is_err());
    assert!(!source_enabled(None).unwrap());
    assert!(source_enabled(Some("true")).unwrap());
    assert!(!source_enabled(Some("false")).unwrap());
    assert!(source_enabled(Some("yes")).is_err());
    assert!(compatible_link_sources(None, Some("false")).is_err());
    assert!(compatible_link_sources(Some(""), None).is_err());
    assert!(compatible_link_sources(Some("soundcloud"), Some("true")).is_err());
    assert!(compatible_link_sources(Some(""), Some("false")).is_ok());
    assert!(compatible_link_sources(Some("soundcloud"), Some("false")).is_ok());
    assert!(compatible_link_sources(Some(",soundcloud,,"), Some("false")).is_ok());
    for sources in [
        "spotify",
        "deezer",
        "discogs",
        "wikidata",
        "audius",
        "archive",
        "openverse",
        "openwhyd",
        "soundcloud,deezer",
        "soundcloud,soundcloud",
        " SoundCloud",
        "unknown",
    ] {
        assert!(
            compatible_link_sources(Some(sources), Some("false")).is_err(),
            "unexpectedly accepted {sources}"
        );
    }
    assert!(max_entities(None).is_err());
    assert_eq!(max_entities(Some("10000000")).unwrap(), 10_000_000);
    assert!(max_entities(Some("99")).is_err());
    assert!(request_interval(None).is_err());
    assert_eq!(
        request_interval(Some("apple=0.5,musicbrainz=2.5")).unwrap(),
        2.5
    );
    assert!(request_interval(Some("musicbrainz=0.5")).is_err());
    assert!(request_interval(Some("musicbrainz=1,musicbrainz=2")).is_err());
    assert!(request_interval(Some("musicbrainz=NaN")).is_err());
    assert!(valid_contact("operator@example.org"));
    assert!(valid_contact("https://example.org/contact"));
    assert!(!valid_contact("operator"));
    assert!(!valid_contact("https://user:password@example.org/"));
    assert!(!valid_contact("https://example.org/?token=secret"));

    let value = serde_json::json!({
        "id": A.to_uppercase(),
        "name": "  A   Fixture \n Artist ",
        "genres": [{"name":"ambient"}, {"name":"ambient"}, {"name":"rock"}]
    });
    let artist = parse_artist(&value, A).unwrap();
    assert_eq!(artist.title, "A Fixture Artist");
    assert_eq!(artist.genres, vec!["ambient", "rock"]);
    assert_eq!(
        artist.document(),
        "artist | A Fixture Artist | A Fixture Artist | ambient | rock"
    );
    assert!(parse_artist(&value, B).is_err());
    assert!(parse_artist(&serde_json::json!({"id": A, "name": "\u{0}bad"}), A).is_err());
    assert!(parse_artist(
        &serde_json::json!({"id": A, "name": "x", "genres": null}),
        A
    )
    .is_err());
    assert!(parse_artist(
        &serde_json::json!({"id": A, "name": "x", "genres": vec![serde_json::json!({"name":"x"}); 101]}),
        A
    )
    .is_err());
    assert!(parse_artist(&serde_json::json!({"id": A, "name": "x".repeat(501)}), A).is_err());
}

#[test]
fn url_relations_are_validated_bounded_and_limited_to_approved_sources() {
    let value = serde_json::json!({
        "id": A,
        "name": "Fixture",
        "relations": [
            {"url":{"resource": format!("https://open.spotify.com/intl-us/artist/{SPOTIFY_A}?tracking=private")}},
            {"url":{"resource": format!("https://www.youtube.com/channel/{CHANNEL}")}},
            {"url":{"resource": format!("https://www.musicbrainz.org/recording/{B}")}},
            {"url":{"resource":"https://www.discogs.com/artist/123"}},
            {"url":{"resource":"https://www.wikidata.org/wiki/Q123"}},
            {"url":{"resource": format!("https://open.spotify.com.evil.example/artist/{SPOTIFY_A}")}},
            {"url":{"resource": format!("https://user:password@open.spotify.com/artist/{SPOTIFY_A}")}},
            {"url":{"resource":"https://soundcloud.com/fixture"}}
        ]
    });
    let artist = parse_artist(&value, A).unwrap();
    assert_eq!(artist.links.len(), 6);
    assert_eq!(
        artist.links[0].url,
        format!("https://open.spotify.com/intl-us/artist/{SPOTIFY_A}?tracking=private")
    );
    assert_eq!(
        artist.links[1].url,
        format!("https://www.youtube.com/channel/{CHANNEL}")
    );
    assert_eq!(artist.links[2].kind, "song");
    assert!(parse_artist(
        &serde_json::json!({"id":A,"name":"Fixture","relations": null}),
        A
    )
    .is_err());
    assert!(parse_artist(
        &serde_json::json!({"id":A,"name":"Fixture","relations":[{"url":{"resource":"https://open.spotify.com/artist/bad"}}]}),
        A
    )
    .is_err());
    let too_many = (0..=MAX_APPROVED_LINKS)
        .map(|index| {
            serde_json::json!({"url":{"resource": format!("https://open.spotify.com/artist/{index:022}")}})
        })
        .collect::<Vec<_>>();
    assert!(parse_artist(
        &serde_json::json!({"id":A,"name":"Fixture","relations":too_many}),
        A
    )
    .is_err());
}

#[tokio::test]
async fn local_http_lookup_validates_contact_shape_status_body_and_timeout() {
    let mock = Mock::start().await;
    let provider = mock.provider(Duration::from_millis(100));
    mock.state.reply(A, Reply::Artist("Fixture Artist")).await;
    let artist = fetch_artist(&provider, A).await.unwrap();
    assert_eq!(artist.title, "Fixture Artist");
    let seen = mock.state.seen.lock().await[0].clone();
    assert_eq!(seen.fmt.as_deref(), Some("json"));
    assert_eq!(seen.inc.as_deref(), Some("url-rels+genres"));
    assert!(seen.user_agent.contains("operator@example.org"));
    assert_eq!(seen.accept, "application/json");

    mock.state
        .reply(A, Reply::Status(StatusCode::TOO_MANY_REQUESTS, "75"))
        .await;
    assert!(matches!(
        fetch_artist(&provider, A).await,
        Err(FetchError::Deferred(_, delay)) if delay >= 75.0
    ));
    mock.state.reply(A, Reply::NonJson).await;
    assert!(matches!(
        fetch_artist(&provider, A).await,
        Err(FetchError::Failed(_))
    ));
    mock.state.reply(A, Reply::Oversized).await;
    assert!(matches!(
        fetch_artist(&provider, A).await,
        Err(FetchError::Failed(_))
    ));
    mock.state.reply(A, Reply::WrongId).await;
    assert!(matches!(
        fetch_artist(&provider, A).await,
        Err(FetchError::Failed(_))
    ));
    mock.state.reply(A, Reply::Slow).await;
    assert!(matches!(
        fetch_artist(&provider, A).await,
        Err(FetchError::Failed("MusicBrainz request timed out"))
    ));
    mock.stop().await;
}

#[tokio::test]
async fn local_http_discography_uses_bounded_browse_requests_and_shared_errors() {
    let mock = Mock::start().await;
    let provider = mock.provider(Duration::from_millis(100));
    let job = CrawlJob {
        key: format!("mb-songs:musicbrainz:global:artist:{A}:25"),
        entity_key: format!("musicbrainz:global:artist:{A}"),
        id: A.into(),
        task: CrawlTask::Songs,
        page: 25,
        token: Uuid::new_v4(),
        attempts: 0,
        admission: String::new(),
    };
    mock.state
        .reply_page(
            "recording",
            A,
            25,
            Reply::Document(serde_json::json!({"recording-count":25,"recordings":[]})),
        )
        .await;
    assert!(discography::fetch_page(&provider, &job).await.is_ok());
    let seen = mock.state.seen.lock().await[0].clone();
    assert_eq!(seen.resource, "recording");
    assert_eq!(seen.id, A);
    assert_eq!(seen.offset.as_deref(), Some("25"));
    assert_eq!(seen.limit.as_deref(), Some("100"));
    assert_eq!(seen.inc.as_deref(), Some("artist-credits"));
    assert_eq!(seen.fmt.as_deref(), Some("json"));
    assert!(seen.user_agent.contains("operator@example.org"));
    assert_eq!(seen.accept, "application/json");
    mock.state
        .reply_page(
            "recording",
            A,
            25,
            Reply::Status(StatusCode::TOO_MANY_REQUESTS, "75"),
        )
        .await;
    assert!(matches!(
        discography::fetch_page(&provider, &job).await,
        Err(FetchError::Deferred(_, delay)) if delay >= 75.0
    ));
    mock.state
        .reply_page("recording", A, 25, Reply::NonJson)
        .await;
    assert!(matches!(
        discography::fetch_page(&provider, &job).await,
        Err(FetchError::Failed(_))
    ));
    mock.state.reply_page("recording", A, 25, Reply::Slow).await;
    assert!(matches!(
        discography::fetch_page(&provider, &job).await,
        Err(FetchError::Failed("MusicBrainz request timed out"))
    ));
    mock.stop().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn priority_wakes_only_verified_musicbrainz_jobs_in_actual_schema() {
    let fixture = Fixture::new().await;
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        let artist = entity(&pool, "musicbrainz", "musicbrainz", "global", "artist", A).await;
        let good = entity(&pool, "musicbrainz", "musicbrainz", "global", "song", B).await;
        let legacy = entity(&pool, "musicbrainz", "listenbrainz", "global", "song", C).await;
        let apple = entity(&pool, "apple", "apple", "us", "song", "123").await;
        let wrong_source = entity(&pool, "musicbrainz", "musicbrainz", "global", "song", D).await;
        for child in [&good, &legacy, &apple, &wrong_source] {
            sqlx::query("INSERT INTO edges(source,target,relation) VALUES ($1,$2,'artist')")
                .bind(child)
                .bind(&artist)
                .execute(&pool)
                .await
                .unwrap();
        }
        let root_expansion = job(
            &pool,
            "mb-albums",
            &artist,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "artist",
            A,
            0,
            false,
        )
        .await;
        let good_job = job(
            &pool,
            "mb-lookup",
            &good,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "song",
            B,
            0,
            false,
        )
        .await;
        let legacy_job = job(
            &pool,
            "mb-lookup",
            &legacy,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "song",
            C,
            0,
            false,
        )
        .await;
        let apple_job = job(
            &pool,
            "lookup",
            &apple,
            "apple",
            "itunes.apple.com",
            "us",
            "song",
            "123",
            0,
            false,
        )
        .await;
        let forged_job = job(
            &pool,
            "mb-lookup",
            &apple,
            "musicbrainz",
            "musicbrainz.org",
            "us",
            "song",
            "123",
            0,
            false,
        )
        .await;
        let wrong_job = job(
            &pool,
            "mb-lookup",
            &wrong_source,
            "listenbrainz",
            "api.listenbrainz.org",
            "global",
            "song",
            D,
            0,
            false,
        )
        .await;

        assert_eq!(
            priority(&pool, A).await,
            (StatusCode::OK, serde_json::json!({"added":1,"removed":0}))
        );
        let root = format!("mb-lookup:{artist}:0");
        let root_row: (f64, f64, bool) =
            sqlx::query_as("SELECT priority,demand_priority,ready FROM jobs WHERE key=$1")
                .bind(root)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(root_row, (10.0, 0.0, true));
        let expansion: (f64, bool) = sqlx::query_as("SELECT priority,ready FROM jobs WHERE key=$1")
            .bind(root_expansion)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(expansion, (10.0, true));
        let good_row: (f64, bool, bool) =
            sqlx::query_as("SELECT priority,ready,due_at<=now() FROM jobs WHERE key=$1")
                .bind(good_job)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(good_row, (10.0, true, true));
        for key in [legacy_job, apple_job, forged_job, wrong_job] {
            let row: (f64, bool, bool) =
                sqlx::query_as("SELECT priority,ready,due_at>now() FROM jobs WHERE key=$1")
                    .bind(key)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(row, (0.0, false, true));
        }

        let forged_key = format!("musicbrainz:global:artist:{E}");
        let forged = job(
            &pool,
            "mb-lookup",
            &forged_key,
            "apple",
            "itunes.apple.com",
            "global",
            "artist",
            E,
            0,
            false,
        )
        .await;
        assert_eq!(priority(&pool, E).await.0, StatusCode::SERVICE_UNAVAILABLE);
        let unchanged: (f64, bool) = sqlx::query_as("SELECT priority,ready FROM jobs WHERE key=$1")
            .bind(forged)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(unchanged, (0.0, false));
        let labels: i64 =
            sqlx::query_scalar("SELECT count(*) FROM priority_artists WHERE entity_key=$1")
                .bind(forged_key)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(labels, 0);

        let dead_key = format!("musicbrainz:global:artist:{F}");
        let dead = job(
            &pool,
            "mb-lookup",
            &dead_key,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "artist",
            F,
            0,
            false,
        )
        .await;
        sqlx::query("UPDATE jobs SET dead=true WHERE key=$1")
            .bind(dead)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(priority(&pool, F).await.0, StatusCode::SERVICE_UNAVAILABLE);
        let absent_artist = format!("musicbrainz:global:artist:{G}");
        let expansion = job(
            &pool,
            "mb-albums",
            &absent_artist,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "artist",
            G,
            0,
            false,
        )
        .await;
        assert_eq!(priority(&pool, G).await.0, StatusCode::OK);
        let expansion_state: (f64, bool, bool) =
            sqlx::query_as("SELECT priority,ready,due_at>now() FROM jobs WHERE key=$1")
                .bind(expansion)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(expansion_state, (0.0, false, true));
        let legacy_artist =
            entity(&pool, "musicbrainz", "listenbrainz", "global", "artist", D).await;
        assert_eq!(priority(&pool, D).await.0, StatusCode::SERVICE_UNAVAILABLE);
        let preserved: (String, i64) = sqlx::query_as(
            "SELECT origin,(SELECT count(*) FROM priority_artists WHERE entity_key=$1) \
             FROM entities WHERE key=$1",
        )
        .bind(legacy_artist)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(preserved, ("listenbrainz".into(), 0));
    })
    .await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn reserved_lanes_yield_to_python_bulk_jobs_without_consuming_the_host_budget() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let artist = format!("musicbrainz:global:artist:{B}");
        let album = format!("musicbrainz:global:album:{D}");
        let mut bulk = Vec::new();
        for (task, entity, kind, id, page) in [
            ("mb-albums", artist.as_str(), "artist", B, 0),
            ("mb-songs", artist.as_str(), "artist", B, 100),
            ("mb-releases", album.as_str(), "album", D, 0),
        ] {
            bulk.push(
                job(
                    &pool,
                    task,
                    entity,
                    "musicbrainz",
                    "musicbrainz.org",
                    "global",
                    kind,
                    id,
                    page,
                    false,
                )
                .await,
            );
        }
        let release = format!("mb-release:{album}:{E}:100");
        sqlx::query(
            "INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,ready,due_at) \
             VALUES ($1,'mb-release',$2,'global','album',$3,100,'musicbrainz','musicbrainz.org', \
                     false,now()+interval '1 day')",
        )
        .bind(&release)
        .bind(&album)
        .bind(E)
        .execute(&pool)
        .await
        .unwrap();
        bulk.push(release);
        let search = "mb-search:global:song:fb8e20fc2e4c3f248c60c39bd652f3c1";
        sqlx::query(
            "INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,ready,due_at) \
             VALUES ($1,'mb-search',NULL,'global','song','ab',0,'musicbrainz','musicbrainz.org', \
                     false,now()+interval '1 day')",
        )
        .bind(search)
        .execute(&pool)
        .await
        .unwrap();
        bulk.push(search.to_owned());
        bulk.push(
            job(
                &pool,
                "ytm-related",
                &artist,
                "musicbrainz",
                "musicbrainz.org",
                "global",
                "artist",
                B,
                0,
                false,
            )
            .await,
        );
        let lookup = format!("mb-lookup:musicbrainz:global:artist:{A}:0");

        for (index, key) in bulk.iter().enumerate() {
            let supported = index < 5;
            sqlx::query("UPDATE jobs SET ready=true,due_at=now()-interval '1 second' WHERE key=$1")
                .bind(key)
                .execute(&pool)
                .await
                .unwrap();
            for lane in 1..=3 {
                set_lane(&pool, lane).await;
                let selected = worker.claim().await.unwrap();
                if supported {
                    assert_eq!(selected.unwrap().key, *key, "{key} lane {lane}");
                    sqlx::query("UPDATE jobs SET lease_token=NULL,lease_until='-infinity' WHERE key=$1")
                        .bind(key)
                        .execute(&pool)
                        .await
                        .unwrap();
                } else {
                    assert!(selected.is_none(), "{key} lane {lane}");
                }
                let unchanged: (i64, bool, bool, bool) = sqlx::query_as(
                    "SELECT crawl_sequence,next_at='-infinity', \
                     (SELECT lease_token IS NULL AND ready FROM jobs WHERE key=$1), \
                     (SELECT lease_token IS NULL AND ready FROM jobs WHERE key=$2) \
                     FROM host_budgets WHERE host='musicbrainz.org'",
                )
                .bind(&lookup)
                .bind(key)
                .fetch_one(&pool)
                .await
                .unwrap();
                assert_eq!(
                    unchanged,
                    (if supported { lane + 1 } else { lane }, !supported, true, true)
                );
            }
            sqlx::query("UPDATE jobs SET ready=false,due_at=now()+interval '1 day' WHERE key=$1")
                .bind(key)
                .execute(&pool)
                .await
                .unwrap();
        }
        let album_lookup = job(
            &pool, "mb-lookup", &album, "musicbrainz", "musicbrainz.org", "global", "album",
            D, 0, true,
        )
        .await;
        sqlx::query("UPDATE jobs SET priority=100 WHERE key=$1")
            .bind(&album_lookup)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
            let album_claim = worker.claim().await.unwrap().unwrap();
            assert_eq!(album_claim.key, album_lookup);
            assert_eq!(album_claim.task, CrawlTask::AlbumLookup);
            sqlx::query(
                "UPDATE jobs SET ready=false,due_at=now()+interval '1 day', \
                 lease_token=NULL,lease_until='-infinity' WHERE key=$1",
            )
            .bind(&album_lookup)
            .execute(&pool)
            .await
            .unwrap();

        let supported = &bulk[0];
        sqlx::query("UPDATE jobs SET ready=true,due_at='2000-01-01 00:00:00+00' WHERE key=$1")
            .bind(supported)
            .execute(&pool)
            .await
            .unwrap();
        for lane in [0_i64, 4] {
            set_lane(&pool, lane).await;
            let selected = worker.claim().await.unwrap().unwrap().key;
            assert_eq!(
                selected.as_str(),
                if lane == 0 { supported.as_str() } else { lookup.as_str() }
            );
            let next: i64 =
                sqlx::query_scalar("SELECT crawl_sequence FROM host_budgets WHERE host='musicbrainz.org'")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(next, (lane + 1) % 5);
            sqlx::query("UPDATE jobs SET lease_token=NULL,lease_until='-infinity' WHERE key=$1")
                .bind(&selected)
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::query("UPDATE jobs SET ready=false,due_at=now()+interval '1 day' WHERE key=$1")
            .bind(supported)
            .execute(&pool)
            .await
            .unwrap();
        let pending = &bulk[2];

        for (description, change) in [
            ("not ready", "ready=false,due_at=now()+interval '1 hour'"),
            ("delayed", "due_at=now()+interval '1 hour'"),
            (
                "leased",
                "lease_token='00000000-0000-4000-8000-000000000001',lease_until=now()+interval '1 hour'",
            ),
            ("dead", "dead=true"),
            ("disabled source", "source='spotify'"),
            ("different host", "host='open.spotify.com'"),
        ] {
            sqlx::query(
                "UPDATE jobs SET source='musicbrainz',host='musicbrainz.org',ready=true,dead=false, \
                 due_at=now()-interval '1 second',lease_token=NULL,lease_until='-infinity' WHERE key=$1",
            )
            .bind(pending)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(&format!("UPDATE jobs SET {change} WHERE key=$1"))
                .bind(pending)
                .execute(&pool)
                .await
                .unwrap();
            set_lane(&pool, 1).await;
            assert_eq!(
                worker.claim().await.unwrap().unwrap().key,
                lookup,
                "{description} job must not reserve a lane"
            );
            sqlx::query("UPDATE jobs SET lease_token=NULL,lease_until='-infinity' WHERE key=$1")
                .bind(&lookup)
                .execute(&pool)
                .await
                .unwrap();
        }

        sqlx::query(
            "UPDATE jobs SET source='musicbrainz',host='musicbrainz.org',ready=true,dead=false, \
             due_at=now()-interval '1 second',lease_token=$2,lease_until=now()-interval '1 second' \
             WHERE key=$1",
        )
        .bind(pending)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();
        set_lane(&pool, 2).await;
        assert_eq!(
            worker.claim().await.unwrap().unwrap().key,
            *pending,
            "expired leases are reclaimable"
        );
        sqlx::query("UPDATE jobs SET lease_token=NULL,lease_until='-infinity' WHERE key=$1")
            .bind(pending)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 2).await;

        let python_token = Uuid::new_v4();
        let mut python = pool.begin().await.unwrap();
        let lane: i64 = sqlx::query_scalar(
            "SELECT crawl_sequence FROM host_budgets \
             WHERE host='musicbrainz.org' AND next_at<=now() FOR UPDATE SKIP LOCKED",
        )
        .fetch_one(&mut *python)
        .await
        .unwrap();
        assert_eq!(lane, 2);
        let selected: String = sqlx::query_scalar(
            "SELECT key FROM jobs WHERE host='musicbrainz.org' AND NOT dead AND ready \
             AND due_at<=now() AND lease_until<=now() AND source='musicbrainz' \
             AND NOT EXISTS (SELECT 1 FROM source_controls s WHERE s.source=jobs.source AND s.paused) \
             AND task IN ('mb-albums','mb-songs','mb-releases','mb-release','mb-search') \
             ORDER BY priority DESC,due_at,key LIMIT 1 FOR UPDATE SKIP LOCKED",
        )
        .fetch_one(&mut *python)
        .await
        .unwrap();
        assert_eq!(&selected, pending);
        sqlx::query("UPDATE jobs SET lease_token=$2,lease_until=now()+interval '5 minutes' WHERE key=$1")
            .bind(&selected)
            .bind(python_token)
            .execute(&mut *python)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE host_budgets SET next_at=clock_timestamp()+interval '1 second', \
             crawl_sequence=(crawl_sequence+1)%5 WHERE host='musicbrainz.org'",
        )
        .execute(&mut *python)
        .await
        .unwrap();
        python.commit().await.unwrap();
        assert!(worker.claim().await.unwrap().is_none(), "Python's host reservation must be honored");
        set_lane(&pool, 3).await;
        assert_eq!(worker.claim().await.unwrap().unwrap().key, lookup);
        sqlx::query("UPDATE jobs SET lease_token=NULL,lease_until='-infinity' WHERE key=$1")
            .bind(&lookup)
            .execute(&pool)
            .await
            .unwrap();

        sqlx::query("UPDATE jobs SET lease_token=NULL,lease_until='-infinity' WHERE key=$1")
            .bind(pending)
            .execute(&pool)
            .await
            .unwrap();
        let mut held = pool.begin().await.unwrap();
        sqlx::query("SELECT key FROM jobs WHERE key=$1 FOR UPDATE")
            .bind(pending)
            .execute(&mut *held)
            .await
            .unwrap();
        set_lane(&pool, 1).await;
        assert_eq!(
            worker.claim().await.unwrap().unwrap().key,
            lookup,
            "a row locked by another dispatcher is skipped just as in Python"
        );
        held.rollback().await.unwrap();
        sqlx::query("UPDATE jobs SET lease_token=NULL,lease_until='-infinity' WHERE key=$1")
            .bind(&lookup)
            .execute(&pool)
            .await
            .unwrap();

        sqlx::query("UPDATE source_controls SET paused=true WHERE source='musicbrainz'")
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 1).await;
        assert!(worker.claim().await.unwrap().is_none());
        let paused_lane: i64 =
            sqlx::query_scalar("SELECT crawl_sequence FROM host_budgets WHERE host='musicbrainz.org'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(paused_lane, 1);
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn priority_discography_pages_ingest_search_and_schedule_atomically() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    mock.state
        .reply(A, Reply::Artist("Discography Artist"))
        .await;
    mock.state
        .reply_page(
            "release-group",
            A,
            0,
            Reply::Document(serde_json::json!({
                "release-group-count":3,
                "release-groups":[
                    {"id":B,"title":"Old album title",
                     "artist-credit":[{"artist":{"id":A,"name":"Discography Artist"}}]},
                    {"id":B,"title":"Discography Album",
                     "artist-credit":[{"name":"Guest","artist":{"id":C}}]}
                ]
            })),
        )
        .await;
    mock.state
        .reply_page(
            "release-group",
            A,
            2,
            Reply::Document(serde_json::json!({
                "release-group-count":3,
                "release-groups":[{"id":D,"title":"Final Album",
                    "artist-credit":[{"artist":{"id":A,"name":"Discography Artist"}}]}]
            })),
        )
        .await;
    mock.state
        .reply_page(
            "recording",
            A,
            0,
            Reply::Document(serde_json::json!({
                "recording-count":2,
                "recordings":[
                    {"id":E,"title":"Discography Recording",
                     "artist-credit":[{"artist":{"id":C,"name":"Guest"}}],
                     "releases":[{"release-group":{"id":B}}]},
                    {"id":F,"title":"Lower Quality Replacement",
                     "artist-credit":[{"artist":{"id":A,"name":"Discography Artist"}}],
                     "releases":[{"release-group":{"id":D}}]}
                ]
            })),
        )
        .await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let mut worker = test_worker(&state, 10_000_000);
    worker.interval = 30.0;
    let app = router(state);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        let high = entity(&pool, "musicbrainz", "musicbrainz", "global", "song", F).await;
        sqlx::query("UPDATE catalog_budget SET entities=1 WHERE singleton")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO source_metrics(source,entities,indexed) VALUES ('musicbrainz',1,0)")
            .execute(&pool).await.unwrap();
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let root = worker.claim().await.unwrap().unwrap();
        assert_eq!(root.task, CrawlTask::Artist);
        worker.process(&root).await.unwrap();

        let next = job(
            &pool, "mb-albums", &root.entity_key, "musicbrainz", "musicbrainz.org",
            "global", "artist", A, 2, false,
        ).await;
        let next_token = Uuid::new_v4();
        sqlx::query(
            "UPDATE jobs SET priority=7,demand_priority=9,attempts=2,last_error='retained', \
             lease_token=$2,lease_until=now()+interval '1 hour' WHERE key=$1",
        )
        .bind(&next).bind(next_token).execute(&pool).await.unwrap();
        set_lane(&pool, 1).await;
        let albums = worker.claim().await.unwrap().unwrap();
        assert_eq!((albums.task, albums.page), (CrawlTask::Albums, 0));
        sqlx::query("UPDATE jobs SET priority=40,demand_priority=30 WHERE key=$1")
            .bind(&albums.key).execute(&pool).await.unwrap();
        worker.process(&albums).await.unwrap();
        let continuation: (f64,f64,i32,Option<String>,Option<Uuid>,bool,bool) = sqlx::query_as(
            "SELECT priority,demand_priority,attempts,last_error,lease_token,NOT ready, \
             due_at>now()+interval '12 hours' FROM jobs WHERE key=$1",
        ).bind(&next).fetch_one(&pool).await.unwrap();
        assert_eq!(continuation, (40.0,30.0,2,Some("retained".into()),Some(next_token),true,true));

        sqlx::query(
            "UPDATE jobs SET lease_token=NULL,lease_until='-infinity',ready=true,due_at=now() WHERE key=$1"
        ).bind(&next).execute(&pool).await.unwrap();
        set_lane(&pool, 1).await;
        let final_album = worker.claim().await.unwrap().unwrap();
        assert_eq!((final_album.task, final_album.page), (CrawlTask::Albums, 2));
        worker.process(&final_album).await.unwrap();
        set_lane(&pool, 1).await;
        let songs = worker.claim().await.unwrap().unwrap();
        assert_eq!((songs.task, songs.page), (CrawlTask::Songs, 0));
        worker.process(&songs).await.unwrap();

        let album_key = format!("musicbrainz:global:album:{B}");
        let song_key = format!("musicbrainz:global:song:{E}");
        let album: (String,String,i32) = sqlx::query_as(
            "SELECT title,artist,quality FROM entities WHERE key=$1"
        ).bind(&album_key).fetch_one(&pool).await.unwrap();
        assert_eq!(album, ("Discography Album".into(),"Guest".into(),0));
        let high_quality: (String,i32) = sqlx::query_as("SELECT title,quality FROM entities WHERE key=$1")
            .bind(&high).fetch_one(&pool).await.unwrap();
        assert_eq!(high_quality, ("Fixture".into(),1));
        let edges: Vec<(String,String,String)> = sqlx::query_as(
            "SELECT source,target,relation FROM edges WHERE source=ANY($1) ORDER BY source,target"
        ).bind(vec![album_key.clone(),song_key.clone(),high.clone()])
         .fetch_all(&pool).await.unwrap();
        assert_eq!(edges, vec![
            (album_key.clone(),format!("musicbrainz:global:artist:{A}"),"artist".into()),
            (album_key.clone(),format!("musicbrainz:global:artist:{C}"),"artist".into()),
            (song_key.clone(),album_key.clone(),"album".into()),
            (song_key.clone(),format!("musicbrainz:global:artist:{C}"),"artist".into()),
            (high.clone(),format!("musicbrainz:global:album:{D}"),"album".into()),
            (high.clone(),format!("musicbrainz:global:artist:{A}"),"artist".into()),
        ]);
        let metrics: (i64,i64,i64) = sqlx::query_as(
            "SELECT (SELECT entities FROM catalog_budget),entities,indexed \
             FROM source_metrics WHERE source='musicbrainz'"
        ).fetch_one(&pool).await.unwrap();
        assert_eq!(metrics,(5,5,0));
        let continuation_keys: Vec<String> = sqlx::query_scalar(
            "SELECT key FROM jobs WHERE key=ANY($1) ORDER BY key"
        ).bind(vec![
            format!("mb-lookup:{album_key}:0"),format!("mb-lookup:{song_key}:0"),
            format!("mb-lookup:musicbrainz:global:artist:{C}:0"),
            format!("mb-lookup:{high}:0"),
        ]).fetch_all(&pool).await.unwrap();
        assert_eq!(continuation_keys.len(), 3);
        assert!(!continuation_keys.contains(&format!("mb-lookup:{high}:0")));
        let identity: String = sqlx::query_scalar(
            "SELECT canonical_id FROM canonical_songs WHERE identity=$1"
        ).bind(format!("musicbrainz:song:{E}")).fetch_one(&pool).await.unwrap();
        assert_eq!(identity, format!("musicbrainz:song:{E}"));

        let response = app.clone().oneshot(
            Request::builder().uri("/v1/search?q=Discography%20Album&kind=album&source=musicbrainz&mode=lexical")
                .body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(response.status(),StatusCode::OK);
        let body: Value = serde_json::from_slice(&to_bytes(response.into_body(),16*1024).await.unwrap()).unwrap();
        assert!(body["results"].as_array().unwrap().iter().any(|row| row["provider_id"] == B));

        let revision: i64 = sqlx::query_scalar("SELECT revision FROM entities WHERE key=$1")
            .bind(&album_key).fetch_one(&pool).await.unwrap();
        let outbox_token = Uuid::new_v4();
        sqlx::query(
            "UPDATE vector_outbox SET lease_token=$2,lease_until=now()+interval '1 hour', \
             attempts=3,dead=true,last_error='retained' WHERE key=$1"
        ).bind(&album_key).bind(outbox_token).execute(&pool).await.unwrap();
        sqlx::query("UPDATE jobs SET ready=true,due_at=now() WHERE key=$1")
            .bind(&albums.key).execute(&pool).await.unwrap();
        set_lane(&pool,1).await;
        let repeat = worker.claim().await.unwrap().unwrap();
        assert_eq!(repeat.key, albums.key);
        worker.process(&repeat).await.unwrap();
        let unchanged: (i64,Option<Uuid>,i32,bool,Option<String>) = sqlx::query_as(
            "SELECT e.revision,o.lease_token,o.attempts,o.dead,o.last_error \
             FROM entities e JOIN vector_outbox o ON o.key=e.key WHERE e.key=$1"
        ).bind(&album_key).fetch_one(&pool).await.unwrap();
        assert_eq!(unchanged,(revision,Some(outbox_token),3,true,Some("retained".into())));
    }).await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn unicode_recording_search_enriches_and_schedules_without_claiming_invalid_jobs() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let query = "strasse οσ σ + café";
    let escaped = "strasse οσ σ \\+ café";
    mock.state
        .reply_search(
            escaped,
            Reply::Document(serde_json::json!({
                "count":4,"offset":0,"recordings":[
                    {"id":E,"title":"Before","artist-credit":[{"artist":{"id":C,"name":"First"}}]},
                    {"id":"not-a-uuid","title":"ignored"},
                    {"id":F,"title":"Do not downgrade",
                     "artist-credit":[{"artist":{"id":A,"name":"Credited"}}]},
                    {"id":E,"title":"Unicode Recording",
                     "artist-credit":[{"artist":{"id":D,"name":"Second"}}]}
                ]
            })),
        )
        .await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let mock_state = mock.state.clone();
    let outcome = tokio::spawn(async move {
        let high = entity(&pool, "musicbrainz", "musicbrainz", "global", "song", F).await;
        sqlx::query("UPDATE catalog_budget SET entities=1 WHERE singleton")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO source_metrics(source,entities,indexed) VALUES ('musicbrainz',1,0)")
            .execute(&pool)
            .await
            .unwrap();
        let existing = job(
            &pool, "mb-lookup", &high, "musicbrainz", "musicbrainz.org", "global",
            "song", F, 0, false,
        )
        .await;
        let lease = Uuid::new_v4();
        sqlx::query(
            "UPDATE jobs SET priority=150,demand_priority=-3,attempts=2,last_error='retain', \
             lease_token=$2,lease_until=now()+interval '1 hour' WHERE key=$1",
        )
        .bind(&existing)
        .bind(lease)
        .execute(&pool)
        .await
        .unwrap();
        let create_search = |value: &str, priority: i32| {
            let pool = pool.clone();
            let value = value.to_owned();
            async move {
                let key: String = sqlx::query_scalar(
                    "SELECT 'mb-search:global:song:'||substr(encode(sha256(convert_to($1,'UTF8')),'hex'),1,32)",
                )
                .bind(&value)
                .fetch_one(&pool)
                .await
                .unwrap();
                sqlx::query(
                    "INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,priority) \
                     VALUES ($1,'mb-search',NULL,'global','song',$2,0,'musicbrainz','musicbrainz.org',$3)",
                )
                .bind(&key)
                .bind(value)
                .bind(f64::from(priority))
                .execute(&pool)
                .await
                .unwrap();
                key
            }
        };
        let invalid = create_search("straße", 1000).await;
        let valid = create_search(query, 80).await;
        let forged = "mb-search:global:song:00000000000000000000000000000000";
        sqlx::query(
            "INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,priority) \
             VALUES ($1,'mb-search',NULL,'global','song','forged query',0,'musicbrainz','musicbrainz.org',1100)",
        )
        .bind(forged)
        .execute(&pool)
        .await
        .unwrap();
        set_lane(&pool, 1).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        assert_eq!(claimed.task, CrawlTask::Search);
        assert_eq!(claimed.key, valid);
        sqlx::query("UPDATE jobs SET priority=120,demand_priority=90 WHERE key=$1")
            .bind(&valid)
            .execute(&pool)
            .await
            .unwrap();
        worker.process(&claimed).await.unwrap();

        let result: (i32, bool, bool, bool) = sqlx::query_as(
            "SELECT attempts,NOT ready,lease_token IS NULL,due_at>now()+interval '29 days' \
             FROM jobs WHERE key=$1",
        )
        .bind(&valid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(result, (0, true, true, true));
        for key in [invalid, forged.into()] {
            let untouched: bool = sqlx::query_scalar(
                "SELECT ready AND lease_token IS NULL AND attempts=0 FROM jobs WHERE key=$1",
            )
            .bind(key)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert!(untouched);
        }
        let song = format!("musicbrainz:global:song:{E}");
        let data: (String, i32) =
            sqlx::query_as("SELECT title,quality FROM entities WHERE key=$1")
                .bind(&song)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(data, ("Unicode Recording".into(), 0));
        let high_title: String = sqlx::query_scalar("SELECT title FROM entities WHERE key=$1")
            .bind(&high)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(high_title, "Fixture");
        let edges: Vec<String> =
            sqlx::query_scalar("SELECT target FROM edges WHERE source=$1 ORDER BY target")
                .bind(&song)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            edges,
            vec![
                format!("musicbrainz:global:artist:{C}"),
                format!("musicbrainz:global:artist:{D}"),
            ]
        );
        let scheduled: (f64, f64) = sqlx::query_as(
            "SELECT priority,demand_priority FROM jobs WHERE key=$1",
        )
        .bind(format!("mb-lookup:{song}:0"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(scheduled, (120.0, 90.0));
        let retained: (f64, f64, i32, Option<String>, Option<Uuid>, bool) = sqlx::query_as(
            "SELECT priority,demand_priority,attempts,last_error,lease_token,NOT ready \
             FROM jobs WHERE key=$1",
        )
        .bind(&existing)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            retained,
            (150.0, 90.0, 2, Some("retain".into()), Some(lease), true)
        );
        let seen = mock_state.seen.lock().await.clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].id, escaped);
        assert_eq!(seen[0].limit.as_deref(), Some("25"));
        assert_eq!(seen[0].offset, None);
        assert_eq!(seen[0].fmt.as_deref(), Some("json"));
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn malformed_search_backlog_cannot_starve_valid_jobs_in_any_lane() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        sqlx::query("INSERT INTO host_budgets(host) VALUES ('musicbrainz.org') ON CONFLICT DO NOTHING")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            r#"INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,priority,ready,due_at)
               SELECT 'mb-search:global:song:'||
                        substr(encode(sha256(convert_to('BAD '||n,'UTF8')),'hex'),1,32),
                      'mb-search',NULL,'global','song','BAD '||n,0,'musicbrainz','musicbrainz.org',
                      100,true,now()-interval '1 hour'
               FROM generate_series(1,1025) n"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        let valid: String = sqlx::query_scalar(
            "SELECT 'mb-search:global:song:'||substr(encode(sha256(convert_to('good query','UTF8')),'hex'),1,32)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,priority,ready,due_at) \
             VALUES ($1,'mb-search',NULL,'global','song','good query',0,'musicbrainz','musicbrainz.org',0,true,now()-interval '1 minute')",
        )
        .bind(&valid)
        .execute(&pool)
        .await
        .unwrap();
        let nonfinite = job(
            &pool,
            "mb-lookup",
            &format!("musicbrainz:global:song:{E}"),
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "song",
            E,
            0,
            true,
        )
        .await;
        sqlx::query("UPDATE jobs SET priority='NaN'::float8,due_at=now()-interval '2 hours' WHERE key=$1")
            .bind(&nonfinite)
            .execute(&pool)
            .await
            .unwrap();
        for lane in [0_i64, 1, 4] {
            set_lane(&pool, lane).await;
            let mut selected = None;
            for _ in 0..20 {
                if let Some(job) = worker.claim().await.unwrap() {
                    selected = Some(job);
                    break;
                }
            }
            let selected = selected.expect("valid search must progress past malformed backlog");
            assert_eq!(selected.key, valid, "lane {lane}");
            let untouched: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM jobs WHERE provider_id LIKE 'BAD %' \
                 AND ready AND lease_token IS NULL AND attempts=0",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(untouched, 1025);
            let nonfinite_untouched: bool =
                sqlx::query_scalar("SELECT lease_token IS NULL AND attempts=0 FROM jobs WHERE key=$1")
                    .bind(&nonfinite)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert!(nonfinite_untouched);
            sqlx::query("UPDATE jobs SET lease_token=NULL,lease_until='-infinity' WHERE key=$1")
                .bind(&valid)
                .execute(&pool)
                .await
                .unwrap();
        }
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn album_lookup_release_pages_and_search_complete_transactionally() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    mock.state
        .reply_detail(
            "release-group",
            B,
            Reply::Document(serde_json::json!({
                "id":B,"title":"Release Album",
                "artist-credit":[{"artist":{"id":A,"name":"Release Artist"}}],
                "genres":[{"name":"ambient"}]
            })),
        )
        .await;
    mock.state
        .reply_page(
            "release",
            B,
            0,
            Reply::Document(serde_json::json!({"releases":[{"id":D},{"id":D}]})),
        )
        .await;
    for (offset, id, title) in [(0, E, "Release Track One"), (1, F, "Release Track Two")] {
        mock.state
            .reply_page(
                "recording",
                D,
                offset,
                Reply::Document(serde_json::json!({
                    "recording-count":2,"recording-offset":offset,"recordings":[{
                        "id":id,"title":title,
                        "artist-credit":[{"artist":{"id":A,"name":"Release Artist"}}]
                    }]
                })),
            )
            .await;
    }
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let app = router(state.clone());
    let mut worker = test_worker(&state, 10_000_000);
    worker.interval = 30.0;
    let pool = fixture.pool.clone();
    let seen = mock.state.clone();
    let outcome = tokio::spawn(async move {
        sqlx::query("INSERT INTO host_budgets(host) VALUES ('musicbrainz.org') ON CONFLICT DO NOTHING")
            .execute(&pool)
            .await
            .unwrap();
        let album = format!("musicbrainz:global:album:{B}");
        let root = job(
            &pool, "mb-lookup", &album, "musicbrainz", "musicbrainz.org", "global", "album", B,
            0, true,
        )
        .await;
        sqlx::query("UPDATE jobs SET priority=10,demand_priority=4 WHERE key=$1")
            .bind(&root)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
        let lookup = worker.claim().await.unwrap().unwrap();
        assert_eq!(lookup.task, CrawlTask::AlbumLookup);
        sqlx::query("UPDATE jobs SET priority=12,demand_priority=8 WHERE key=$1")
            .bind(&root)
            .execute(&pool)
            .await
            .unwrap();
        worker.process(&lookup).await.unwrap();
        let listing = format!("mb-releases:{album}:0");
        let listing_state: (f64, f64, bool) =
            sqlx::query_as("SELECT priority,demand_priority,ready FROM jobs WHERE key=$1")
                .bind(&listing)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(listing_state, (12.0, 8.0, true));

        set_lane(&pool, 1).await;
        let releases = worker.claim().await.unwrap().unwrap();
        assert_eq!(releases.task, CrawlTask::Releases);
        assert_eq!(releases.key, listing);
        sqlx::query("UPDATE jobs SET priority=15,demand_priority=9 WHERE key=$1")
            .bind(&listing)
            .execute(&pool)
            .await
            .unwrap();
        worker.process(&releases).await.unwrap();
        let first = format!("mb-release:{album}:{D}:0");
        sqlx::query("INSERT INTO album_tracklists(album_key,expected) VALUES ($1,1)")
            .bind(&album).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO album_tracks(album_key,song_key,disc,position) VALUES ($1,$2,1,1)")
            .bind(&album).bind(format!("musicbrainz:global:song:{E}"))
            .execute(&pool).await.unwrap();
        let release_state: (f64, f64, bool, i64) = sqlx::query_as(
            "SELECT priority,demand_priority,ready, \
             (SELECT count(*) FROM jobs WHERE task='mb-release') FROM jobs WHERE key=$1",
        )
        .bind(&first)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(release_state, (15.0, 9.0, true, 1));

        set_lane(&pool, 1).await;
        let page0 = worker.claim().await.unwrap().unwrap();
        assert_eq!(page0.task, CrawlTask::Release);
        assert_eq!(page0.key, first);
        sqlx::query("UPDATE jobs SET priority=18,demand_priority=11 WHERE key=$1")
            .bind(&first)
            .execute(&pool)
            .await
            .unwrap();
        worker.process(&page0).await.unwrap();
        let listing: (i32, i64) = sqlx::query_as(
            "SELECT expected,(SELECT count(*) FROM album_tracks WHERE album_key=$1) FROM album_tracklists WHERE album_key=$1"
        ).bind(&album).fetch_one(&pool).await.unwrap();
        assert_eq!(listing, (1, 1));
        let second = format!("mb-release:{album}:{D}:1");
        let page_state: (f64, f64, bool) =
            sqlx::query_as("SELECT priority,demand_priority,ready FROM jobs WHERE key=$1")
                .bind(&second)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(page_state, (18.0, 11.0, true));
        set_lane(&pool, 1).await;
        let page1 = worker.claim().await.unwrap().unwrap();
        assert_eq!(page1.key, second);
        worker.process(&page1).await.unwrap();

        let song = format!("musicbrainz:global:song:{E}");
        let edges: Vec<(String, String)> =
            sqlx::query_as("SELECT source,target FROM edges WHERE target=$1 ORDER BY source")
                .bind(&album)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            edges,
            vec![
                (song.clone(), album.clone()),
                (format!("musicbrainz:global:song:{F}"), album.clone()),
            ]
        );
        let metrics: (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT entities FROM catalog_budget),entities,indexed, \
             (SELECT count(*) FROM vector_outbox) FROM source_metrics WHERE source='musicbrainz'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(metrics, (3, 3, 0, 3));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v1/search?q=Release%20Track%20Two&kind=song&source=musicbrainz&mode=lexical")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 16 * 1024).await.unwrap()).unwrap();
        assert!(body["results"].as_array().unwrap().iter().any(|row| row["provider_id"] == F));

        let revision: i64 = sqlx::query_scalar("SELECT revision FROM entities WHERE key=$1")
            .bind(&song)
            .fetch_one(&pool)
            .await
            .unwrap();
        let outbox_token = Uuid::new_v4();
        sqlx::query(
            "UPDATE vector_outbox SET lease_token=$2,lease_until=now()+interval '1 hour', \
             attempts=3,dead=true,last_error='retained' WHERE key=$1",
        )
        .bind(&song)
        .bind(outbox_token)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE jobs SET ready=true,due_at=now() WHERE key=$1")
            .bind(&first)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 1).await;
        let repeat = worker.claim().await.unwrap().unwrap();
        assert_eq!(repeat.key, first);
        worker.process(&repeat).await.unwrap();
        let listing: (i32, i64) = sqlx::query_as(
            "SELECT expected,(SELECT count(*) FROM album_tracks WHERE album_key=$1) FROM album_tracklists WHERE album_key=$1"
        ).bind(&album).fetch_one(&pool).await.unwrap();
        assert_eq!(listing, (1, 1));
        let unchanged: (i64, Option<Uuid>, i32, bool, Option<String>) = sqlx::query_as(
            "SELECT e.revision,o.lease_token,o.attempts,o.dead,o.last_error \
             FROM entities e JOIN vector_outbox o ON o.key=e.key WHERE e.key=$1",
        )
        .bind(&song)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(unchanged, (revision, Some(outbox_token), 3, true, Some("retained".into())));
        sqlx::query("UPDATE jobs SET ready=true,due_at=now() WHERE key=$1")
            .bind(&first).execute(&pool).await.unwrap();
        set_lane(&pool, 1).await;
        let stale = worker.claim().await.unwrap().unwrap();
        assert_eq!(stale.key, first);
        seen.reply_page("recording", D, 0, Reply::Document(serde_json::json!({
            "recording-count":2,"recording-offset":1,
            "recordings":[{"id":E,"title":"Wrong page"}]
        }))).await;
        assert!(discography::fetch_page(&worker.provider, &stale).await.is_err());
        seen.reply_page("recording", D, 0, Reply::Document(serde_json::json!({
            "recording-count":2,"recording-offset":0,
            "recordings":[{"id":E,"title":"Release Track One"}]
        }))).await;
        let valid = discography::fetch_page(&worker.provider, &stale).await.unwrap();
        sqlx::query("UPDATE jobs SET lease_token=$2 WHERE key=$1")
            .bind(&first).bind(Uuid::new_v4()).execute(&pool).await.unwrap();
        assert_eq!(
            discography::ingest_page(&worker, &stale, &valid, false).await.unwrap(),
            IngestOutcome::LeaseLost
        );
        let listing: (i32, i64) = sqlx::query_as(
            "SELECT expected,(SELECT count(*) FROM album_tracks WHERE album_key=$1) FROM album_tracklists WHERE album_key=$1"
        ).bind(&album).fetch_one(&pool).await.unwrap();
        assert_eq!(listing, (1, 1));
        let preserved: (String, i32, i32) = sqlx::query_as(
            "SELECT song_key,disc,position FROM album_tracks WHERE album_key=$1",
        )
        .bind(&album)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(preserved, (song.clone(), 1, 1));
        let stale_revision: i64 = sqlx::query_scalar("SELECT revision FROM entities WHERE key=$1")
            .bind(&song)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stale_revision, revision);
        let seen = seen.seen.lock().await.clone();
        assert_eq!(seen.len(), 7);
        assert_eq!((seen[0].resource, seen[0].id.as_str()), ("release-group", B));
        assert_eq!((seen[1].resource, seen[1].id.as_str()), ("release", B));
        assert_eq!(seen[1].limit.as_deref(), Some("3"));
        assert_eq!(seen[1].offset.as_deref(), Some("0"));
        assert_eq!((seen[2].resource, seen[2].id.as_str()), ("recording", D));
        assert_eq!(seen[2].offset.as_deref(), Some("0"));
        assert_eq!(seen[3].offset.as_deref(), Some("1"));
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn album_continuation_collisions_pauses_and_reclaimed_leases_fail_closed() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    mock.state
        .reply_detail(
            "release-group",
            B,
            Reply::Document(serde_json::json!({"id":B,"title":"Conflicting Album"})),
        )
        .await;
    mock.state
        .reply_page(
            "release",
            C,
            0,
            Reply::Document(serde_json::json!({"releases":[{"id":D}]})),
        )
        .await;
    mock.state
        .reply_page(
            "release",
            E,
            0,
            Reply::Document(serde_json::json!({"releases":[{"id":F}]})),
        )
        .await;
    mock.state
        .reply_page(
            "release",
            A,
            0,
            Reply::Document(serde_json::json!({"releases":[{"id":G}]})),
        )
        .await;
    mock.state
        .reply_page(
            "release",
            D,
            0,
            Reply::Document(serde_json::json!({"releases":[{"id":"invalid"}]})),
        )
        .await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let mut worker = test_worker(&state, 10_000_000);
    worker.interval = 30.0;
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        sqlx::query("INSERT INTO host_budgets(host) VALUES ('musicbrainz.org') ON CONFLICT DO NOTHING")
            .execute(&pool)
            .await
            .unwrap();
        let forged = vec![
            format!("mb-release:musicbrainz:global:album:{G}:{D}:0"),
            format!("mb-release:musicbrainz:global:album:{E}:{F}:1000"),
            format!("mb-releases:musicbrainz:global:album:{G}:0"),
        ];
        sqlx::query(
            "INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,priority) \
             VALUES ($1,'mb-release',$2,'global','album',$3,0,'musicbrainz','musicbrainz.org',100), \
                    ($4,'mb-release',$5,'global','album',$6,1000,'musicbrainz','musicbrainz.org',100), \
                    ($7,'mb-releases',$8,'global','album',$9,0,'musicbrainz','musicbrainz.org',100)",
        )
        .bind(&forged[0])
        .bind(format!("musicbrainz:global:album:{E}"))
        .bind(D)
        .bind(&forged[1])
        .bind(format!("musicbrainz:global:album:{E}"))
        .bind(F)
        .bind(&forged[2])
        .bind(format!("musicbrainz:global:album:{G}"))
        .bind(E)
        .execute(&pool)
        .await
        .unwrap();
        let album = format!("musicbrainz:global:album:{B}");
        let root = job(
            &pool, "mb-lookup", &album, "musicbrainz", "musicbrainz.org", "global", "album", B,
            0, true,
        )
        .await;
        let collision = format!("mb-releases:{album}:0");
        sqlx::query(
            "INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,ready,due_at) \
             VALUES ($1,'lookup',$2,'global','album',$3,0,'apple','itunes.apple.com',false,now()+interval '1 day')",
        )
        .bind(&collision)
        .bind(&album)
        .bind(B)
        .execute(&pool)
        .await
        .unwrap();
        set_lane(&pool, 4).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        assert_eq!(claimed.key, root);
        worker.process(&claimed).await.unwrap();
        let failed: (i32, Option<String>, i64, i64, String) = sqlx::query_as(
            "SELECT attempts,last_error,(SELECT count(*) FROM entities WHERE key=$2), \
             (SELECT count(*) FROM vector_outbox WHERE key=$2), \
             (SELECT source FROM jobs WHERE key=$3) FROM jobs WHERE key=$1",
        )
        .bind(&root)
        .bind(&album)
        .bind(&collision)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            failed,
            (1, Some("Conflicting catalog entity or continuation evidence".into()), 0, 0,             "apple".into())
        );

        let other_album = entity(&pool, "musicbrainz", "musicbrainz", "global", "album", C).await;
        let releases = job(
            &pool, "mb-releases", &other_album, "musicbrainz", "musicbrainz.org", "global",
            "album", C, 0, true,
        )
        .await;
        let collision = format!("mb-release:{other_album}:{D}:0");
        sqlx::query(
            "INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,ready,due_at) \
             VALUES ($1,'lookup',$2,'global','album',$3,0,'apple','itunes.apple.com',false,now()+interval '1 day')",
        )
        .bind(&collision)
        .bind(&other_album)
        .bind(D)
        .execute(&pool)
        .await
        .unwrap();
        set_lane(&pool, 1).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        assert_eq!(claimed.key, releases);
        worker.process(&claimed).await.unwrap();
        let state: (i32, Option<String>, String) = sqlx::query_as(
            "SELECT attempts,last_error,(SELECT source FROM jobs WHERE key=$2) FROM jobs WHERE key=$1",
        )
        .bind(&releases)
        .bind(&collision)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            state,
            (1, Some("Conflicting catalog entity or continuation evidence".into()),             "apple".into())
        );

        let third_album = format!("musicbrainz:global:album:{E}");
        let third = job(
            &pool, "mb-releases", &third_album, "musicbrainz", "musicbrainz.org", "global",
            "album", E, 0, true,
        )
        .await;
        set_lane(&pool, 1).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        assert_eq!(claimed.key, third);
        let page = discography::fetch_releases(&worker.provider, &claimed)
            .await
            .unwrap();
        sqlx::query("UPDATE source_controls SET paused=true WHERE source='musicbrainz'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            discography::ingest_releases(&worker, &claimed, &page).await.unwrap(),
            IngestOutcome::Paused
        );
        sqlx::query("UPDATE source_controls SET paused=false WHERE source='musicbrainz'")
            .execute(&pool)
            .await
            .unwrap();
        let replacement = Uuid::new_v4();
        sqlx::query("UPDATE jobs SET lease_token=$2 WHERE key=$1")
            .bind(&third)
            .bind(replacement)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            discography::ingest_releases(&worker, &claimed, &page).await.unwrap(),
            IngestOutcome::LeaseLost
        );
        let untouched: (Option<Uuid>, i32, i64) = sqlx::query_as(
            "SELECT lease_token,attempts,(SELECT count(*) FROM jobs WHERE key=$2) FROM jobs WHERE key=$1",
        )
        .bind(&third)
        .bind(format!("mb-release:{third_album}:{F}:0"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(untouched, (Some(replacement), 0, 0));
        let legacy = entity(&pool, "musicbrainz", "listenbrainz", "global", "album", A).await;
        let legacy_job = job(
            &pool,
            "mb-releases",
            &legacy,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "album",
            A,
            0,
            true,
        )
        .await;
        set_lane(&pool, 1).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        assert_eq!(claimed.key, legacy_job);
        worker.process(&claimed).await.unwrap();
        let preserved: (String, i32, i64) = sqlx::query_as(
            "SELECT (SELECT origin FROM entities WHERE key=$2),attempts, \
             (SELECT count(*) FROM jobs WHERE key=$3) FROM jobs WHERE key=$1",
        )
        .bind(&legacy_job)
        .bind(&legacy)
        .bind(format!("mb-release:{legacy}:{G}:0"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(preserved, ("listenbrainz".into(), 1, 0));
        let invalid_album = format!("musicbrainz:global:album:{D}");
        let invalid = job(
            &pool,
            "mb-releases",
            &invalid_album,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "album",
            D,
            0,
            true,
        )
        .await;
        set_lane(&pool, 1).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        assert_eq!(claimed.key, invalid);
        worker.process(&claimed).await.unwrap();
        let failed: (i32, Option<String>, bool, i64) = sqlx::query_as(
            "SELECT attempts,last_error,NOT ready, \
             (SELECT count(*) FROM jobs WHERE task='mb-release' AND entity_key=$2) \
             FROM jobs WHERE key=$1",
        )
        .bind(&invalid)
        .bind(&invalid_album)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            failed,
            (
                1,
                Some("Invalid or oversized MusicBrainz browse page".into()),
                true,
                0
            )
        );
        let forged_untouched: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM jobs WHERE key=ANY($1) AND lease_token IS NULL AND attempts=0",
        )
        .bind(forged)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(forged_untouched, 3);
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn recording_lookup_enriches_fenced_shared_job_without_cross_provider_merges() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let detail = serde_json::json!({
        "id":E,"title":"Enriched Recording","length":125000,"video":false,
        "disambiguation":"Live   version",
        "artist-credit":[
            {"artist":{"id":C,"name":"First"},"joinphrase":" & "},
            {"artist":{"id":D,"name":"Second"}}
        ],
        "releases":[{"release-group":{"id":B}}],
        "genres":[{"name":"ambient"}],
        "relations":[
            {"url":{"resource":format!("https://musicbrainz.org/artist/{A}")}},
            {"url":{"resource":format!("https://open.spotify.com/artist/{SPOTIFY_A}")}}
        ]
    });
    mock.state
        .reply_detail("recording", E, Reply::Document(detail.clone()))
        .await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let mock_state = mock.state.clone();
    let outcome = tokio::spawn(async move {
        let song = entity(&pool, "musicbrainz", "musicbrainz", "global", "song", E).await;
        sqlx::query(
            "UPDATE entities SET quality=0,title='Earlier',artist='', \
             document='song | Earlier',indexed_revision=revision WHERE key=$1",
        )
        .bind(&song)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE catalog_budget SET entities=1 WHERE singleton")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO source_metrics(source,entities,indexed) VALUES ('musicbrainz',1,1)")
            .execute(&pool)
            .await
            .unwrap();
        let outbox_lease = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO vector_outbox(key,revision,lease_token,lease_until,attempts,dead,last_error) \
             SELECT key,revision,$2,now()+interval '1 hour',7,true,'old' FROM entities WHERE key=$1",
        )
        .bind(&song)
        .bind(outbox_lease)
        .execute(&pool)
        .await
        .unwrap();
        let prior_revision: i64 = sqlx::query_scalar("SELECT revision FROM entities WHERE key=$1")
            .bind(&song)
            .fetch_one(&pool)
            .await
            .unwrap();
        let key = job(
            &pool, "mb-lookup", &song, "musicbrainz", "musicbrainz.org", "global", "song",
            E, 0, true,
        )
        .await;
        sqlx::query("UPDATE jobs SET priority=30,demand_priority=20 WHERE key=$1")
            .bind(&key)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
        let lookup = worker.claim().await.unwrap().unwrap();
        assert_eq!(lookup.task, CrawlTask::SongLookup);
        worker.process(&lookup).await.unwrap();
        let stored: (String, String, i32, i64, i64, Option<Uuid>, i32, bool) =
            sqlx::query_as(
                "SELECT e.title,e.artist,e.quality,e.revision,o.revision,o.lease_token,o.attempts,o.dead \
                 FROM entities e JOIN vector_outbox o ON o.key=e.key WHERE e.key=$1",
            )
            .bind(&song)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!((&stored.0, &stored.1, stored.2), (&"Enriched Recording".to_string(), &"First & Second".to_string(), 1));
        assert!(stored.3 > prior_revision);
        assert_eq!((stored.4, stored.5, stored.6, stored.7), (stored.3, Some(outbox_lease), 0, false));
        let metadata: String = sqlx::query_scalar(
            "SELECT metadata::text FROM entity_annotations WHERE key=$1",
        )
        .bind(&song)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&metadata).unwrap(),
            serde_json::json!({"duration_ms":125000,"video":false,"disambiguation":"Live version"})
        );
        let edges: Vec<(String, String)> =
            sqlx::query_as("SELECT target,relation FROM edges WHERE source=$1 ORDER BY target")
                .bind(&song)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            edges,
            vec![
                (format!("musicbrainz:global:album:{B}"), "album".into()),
                (format!("musicbrainz:global:artist:{C}"), "artist".into()),
                (format!("musicbrainz:global:artist:{D}"), "artist".into()),
            ]
        );
        let targets = [
            format!("mb-lookup:musicbrainz:global:artist:{C}:0"),
            format!("mb-lookup:musicbrainz:global:artist:{D}:0"),
            format!("mb-lookup:musicbrainz:global:album:{B}:0"),
        ];
        let boosted: Vec<(f64, f64)> =
            sqlx::query_as("SELECT priority,demand_priority FROM jobs WHERE key=ANY($1)")
                .bind(targets.to_vec())
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(boosted.len(), 3);
        assert!(boosted.iter().all(|values| *values == (30.0, 20.0)));
        let link_target: (f64, f64) = sqlx::query_as(
            "SELECT priority,demand_priority FROM jobs WHERE key=$1",
        )
        .bind(format!("mb-lookup:musicbrainz:global:artist:{A}:0"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(link_target, (5.0, 0.0));
        let raw: (String, String) = sqlx::query_as(
            "SELECT url,canonical_status FROM entity_links WHERE key=$1 AND provider='spotify'",
        )
        .bind(&song)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(raw, (format!("https://open.spotify.com/artist/{SPOTIFY_A}"), "unreviewed".into()));
        let external: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM jobs WHERE source<>'musicbrainz'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(external, 0);

        sqlx::query("UPDATE jobs SET ready=true,due_at=now(),priority=100 WHERE key=$1")
            .bind(&key)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
        let repeat = worker.claim().await.unwrap().unwrap();
        assert_eq!(repeat.key, key);
        worker.process(&repeat).await.unwrap();
        let revision: i64 = sqlx::query_scalar("SELECT revision FROM entities WHERE key=$1")
            .bind(&song)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(revision, stored.3);

        let mut policy = detail.clone();
        policy["relations"].as_array_mut().unwrap().push(serde_json::json!({
            "url":{"resource":format!("https://open.spotify.com/track/{SPOTIFY_B}?raw=1")}
        }));
        mock_state.reply_detail("recording", E, Reply::Document(policy)).await;
        sqlx::query("UPDATE jobs SET ready=true,due_at=now(),priority=100 WHERE key=$1")
            .bind(&key)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
        let guarded = worker.claim().await.unwrap().unwrap();
        worker.process(&guarded).await.unwrap();
        let blocked: (i32, bool, bool, Option<String>) = sqlx::query_as(
            "SELECT attempts,NOT ready,due_at>now()+interval '23 hours',last_error FROM jobs WHERE key=$1",
        )
        .bind(&key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(blocked, (0, true, true, Some("MusicBrainz recording links require cross-provider policy review".into())));
        let track_link: (String, String) = sqlx::query_as(
            "SELECT url,canonical_status FROM entity_links WHERE key=$1 AND provider='spotify' AND kind='song'",
        )
        .bind(&song)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(track_link, (format!("https://open.spotify.com/track/{SPOTIFY_B}?raw=1"), "unreviewed".into()));
        let cross_groups: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM canonical_songs WHERE identity LIKE 'spotify:%'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(cross_groups, 0);
        let seen = mock_state.seen.lock().await.clone();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].resource, "recording");
        assert_eq!(seen[0].inc.as_deref(), Some("artist-credits+releases+release-groups+url-rels+genres"));
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn recording_lookup_preserves_zero_priority_continuations_and_fences_failures() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let mock_state = mock.state.clone();
    let outcome = tokio::spawn(async move {
        let song = format!("musicbrainz:global:song:{E}");
        let artist = format!("musicbrainz:global:artist:{C}");
        let lookup = job(
            &pool, "mb-lookup", &song, "musicbrainz", "musicbrainz.org", "global", "song",
            E, 0, true,
        )
        .await;
        sqlx::query("UPDATE jobs SET priority=-5,demand_priority=0 WHERE key=$1")
            .bind(&lookup)
            .execute(&pool)
            .await
            .unwrap();
        let target = job(
            &pool, "mb-lookup", &artist, "musicbrainz", "musicbrainz.org", "global", "artist",
            C, 0, false,
        )
        .await;
        let token = Uuid::new_v4();
        sqlx::query(
            "UPDATE jobs SET priority=-10,demand_priority=-4,attempts=2,last_error='retain', \
             lease_token=$2,lease_until=now()+interval '1 hour' WHERE key=$1",
        )
        .bind(&target)
        .bind(token)
        .execute(&pool)
        .await
        .unwrap();
        mock_state
            .reply_detail(
                "recording",
                E,
                Reply::Document(serde_json::json!({
                    "id":E,"title":"Zero Scheduling",
                    "artist-credit":[{"artist":{"id":C,"name":"Credit"}}]
                })),
            )
            .await;
        set_lane(&pool, 4).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        assert_eq!(claimed.task, CrawlTask::SongLookup);
        worker.process(&claimed).await.unwrap();
        let self_state: (f64, f64, bool) =
            sqlx::query_as("SELECT priority,demand_priority,NOT ready FROM jobs WHERE key=$1")
                .bind(&lookup)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(self_state, (0.0, 0.0, true));
        let target_state: (f64, f64, i32, Option<String>, Option<Uuid>, bool) = sqlx::query_as(
            "SELECT priority,demand_priority,attempts,last_error,lease_token,NOT ready FROM jobs WHERE key=$1",
        )
        .bind(&target)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            target_state,
            (0.0, -4.0, 2, Some("retain".into()), Some(token), true)
        );

        let second = format!("musicbrainz:global:song:{F}");
        let failing = job(
            &pool, "mb-lookup", &second, "musicbrainz", "musicbrainz.org", "global", "song",
            F, 0, true,
        )
        .await;
        let invalid = job(
            &pool, "mb-lookup", &format!("musicbrainz:global:artist:{D}"), "spotify",
            "open.spotify.com", "global", "artist", D, 0, false,
        )
        .await;
        mock_state
            .reply_detail(
                "recording",
                F,
                Reply::Document(serde_json::json!({
                    "id":F,"title":"Rollback",
                    "artist-credit":[{"artist":{"id":D,"name":"Invalid continuation"}}]
                })),
            )
            .await;
        set_lane(&pool, 4).await;
        let rejected = worker.claim().await.unwrap().unwrap();
        assert_eq!(rejected.key, failing);
        worker.process(&rejected).await.unwrap();
        let state: (i32, i64, i64, String) = sqlx::query_as(
            "SELECT attempts,(SELECT count(*) FROM entities WHERE key=$2), \
             (SELECT count(*) FROM entity_annotations WHERE key=$2), \
             (SELECT source FROM jobs WHERE key=$3) FROM jobs WHERE key=$1",
        )
        .bind(&failing)
        .bind(&second)
        .bind(&invalid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, (1, 0, 0, "spotify".into()));

        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        mock_state
            .reply_detail(
                "recording",
                F,
                Reply::HeldDocument(
                    started.clone(),
                    release.clone(),
                    serde_json::json!({"id":F,"title":"Must Not Commit"}),
                ),
            )
            .await;
        sqlx::query("UPDATE jobs SET ready=true,due_at=now(),attempts=0,last_error=NULL WHERE key=$1")
            .bind(&failing)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        let processing = tokio::spawn({
            let worker = worker.clone();
            async move { worker.process(&claimed).await }
        });
        tokio::time::timeout(Duration::from_secs(3), started.notified())
            .await
            .unwrap();
        let replacement = Uuid::new_v4();
        sqlx::query("UPDATE jobs SET lease_token=$2,lease_until=now()+interval '5 minutes' WHERE key=$1")
            .bind(&failing)
            .bind(replacement)
            .execute(&pool)
            .await
            .unwrap();
        release.notify_one();
        processing.await.unwrap().unwrap();
        let fenced: (Option<Uuid>, i64, i64) = sqlx::query_as(
            "SELECT lease_token,(SELECT count(*) FROM entities WHERE key=$2), \
             (SELECT count(*) FROM vector_outbox WHERE key=$2) FROM jobs WHERE key=$1",
        )
        .bind(&failing)
        .bind(&second)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(fenced, (Some(replacement), 0, 0));
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn discography_failures_rollback_pages_and_preserve_shared_retry_rules() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 100);
    let pool = fixture.pool.clone();
    let mock_state = mock.state.clone();
    let outcome = tokio::spawn(async move {
        let root = format!("musicbrainz:global:artist:{A}");
        let page = job(
            &pool,
            "mb-songs",
            &root,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "artist",
            A,
            0,
            true,
        )
        .await;
        mock_state
            .reply_page(
                "recording",
                A,
                0,
                Reply::Document(serde_json::json!({
                    "recording-count":1,"recordings":[{"id":"invalid","title":"Bad"}]
                })),
            )
            .await;
        set_lane(&pool, 1).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        worker.process(&claimed).await.unwrap();
        let failed: (i32, bool, bool, i64) = sqlx::query_as(
            "SELECT attempts,NOT ready,lease_token IS NULL, \
             (SELECT count(*) FROM entities) FROM jobs WHERE key=$1",
        )
        .bind(&page)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(failed, (1, true, true, 0));

        mock_state
            .reply_page(
                "recording",
                A,
                0,
                Reply::Document(serde_json::json!({
                    "recording-count":1,"recordings":[{"id":E,"title":"Bounded"}]
                })),
            )
            .await;
        sqlx::query("UPDATE catalog_budget SET entities=100 WHERE singleton")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE jobs SET ready=true,due_at=now(),attempts=0,last_error=NULL WHERE key=$1",
        )
        .bind(&page)
        .execute(&pool)
        .await
        .unwrap();
        set_lane(&pool, 1).await;
        let capacity = worker.claim().await.unwrap().unwrap();
        worker.process(&capacity).await.unwrap();
        let failed: (i32, i64, i64, i64) = sqlx::query_as(
            "SELECT j.attempts,(SELECT entities FROM catalog_budget), \
             (SELECT count(*) FROM entities),(SELECT count(*) FROM vector_outbox) \
             FROM jobs j WHERE j.key=$1",
        )
        .bind(&page)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(failed, (1, 100, 0, 0));

        let legacy = entity(&pool, "musicbrainz", "listenbrainz", "global", "artist", C).await;
        sqlx::query("UPDATE catalog_budget SET entities=1 WHERE singleton")
            .execute(&pool)
            .await
            .unwrap();
        mock_state.reply_page(
            "recording",A,0,Reply::Document(serde_json::json!({
                "recording-count":1,"recordings":[{
                    "id":E,"title":"Bounded","artist-credit":[{"artist":{"id":C,"name":"Legacy"}}]
                }]
            }))
        ).await;
        sqlx::query(
            "UPDATE jobs SET ready=true,due_at=now(),attempts=0,last_error=NULL WHERE key=$1",
        )
        .bind(&page)
        .execute(&pool)
        .await
        .unwrap();
        set_lane(&pool, 1).await;
        let conflicting = worker.claim().await.unwrap().unwrap();
        worker.process(&conflicting).await.unwrap();
        let conflict: (i32, i64, i64, String) = sqlx::query_as(
            "SELECT j.attempts,(SELECT count(*) FROM entities WHERE key=$2), \
             (SELECT count(*) FROM edges),(SELECT origin FROM entities WHERE key=$3) \
             FROM jobs j WHERE j.key=$1",
        )
        .bind(&page)
        .bind(format!("musicbrainz:global:song:{E}"))
        .bind(&legacy)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(conflict, (1, 0, 0, "listenbrainz".into()));

        sqlx::query("DELETE FROM entities WHERE key=$1")
            .bind(&legacy)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE catalog_budget SET entities=0 WHERE singleton")
            .execute(&pool)
            .await
            .unwrap();
        let malformed = job(
            &pool,
            "mb-lookup",
            &format!("musicbrainz:global:song:{E}"),
            "spotify",
            "open.spotify.com",
            "global",
            "song",
            E,
            0,
            false,
        )
        .await;
        sqlx::query(
            "UPDATE jobs SET ready=true,due_at=now(),attempts=0,last_error=NULL WHERE key=$1",
        )
        .bind(&page)
        .execute(&pool)
        .await
        .unwrap();
        set_lane(&pool, 1).await;
        let conflicting = worker.claim().await.unwrap().unwrap();
        worker.process(&conflicting).await.unwrap();
        let rolled_back: (i32, i64, i64, String) = sqlx::query_as(
            "SELECT j.attempts,(SELECT count(*) FROM entities), \
             (SELECT count(*) FROM vector_outbox),(SELECT source FROM jobs WHERE key=$2) \
             FROM jobs j WHERE j.key=$1",
        )
        .bind(&page)
        .bind(&malformed)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rolled_back, (1, 0, 0, "spotify".into()));

        mock_state
            .reply_page(
                "recording",
                A,
                0,
                Reply::Status(StatusCode::TOO_MANY_REQUESTS, "70"),
            )
            .await;
        sqlx::query(
            "UPDATE jobs SET ready=true,due_at=now(),attempts=0,last_error=NULL WHERE key=$1",
        )
        .bind(&page)
        .execute(&pool)
        .await
        .unwrap();
        set_lane(&pool, 1).await;
        let limited = worker.claim().await.unwrap().unwrap();
        worker.process(&limited).await.unwrap();
        let backoff: (i32, bool, bool, bool) = sqlx::query_as(
            "SELECT attempts,NOT ready,due_at>now()+interval '60 seconds', \
             (SELECT next_at>now()+interval '60 seconds' FROM host_budgets \
              WHERE host='musicbrainz.org') FROM jobs WHERE key=$1",
        )
        .bind(&page)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(backoff, (0, true, true, true));
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn discography_contention_pause_and_reclaimed_leases_never_ack_partial_pages() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(3))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let mock_state = mock.state.clone();
    let outcome = tokio::spawn(async move {
        let root = format!("musicbrainz:global:artist:{A}");
        let page = job(
            &pool,"mb-songs",&root,"musicbrainz","musicbrainz.org","global","artist",A,0,true
        ).await;
        let document = serde_json::json!({
            "recording-count":1,"recordings":[{"id":E,"title":"Lease Fixture"}]
        });
        mock_state.reply_page("recording",A,0,Reply::Document(document.clone())).await;
        set_lane(&pool,1).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        let mut budget = pool.begin().await.unwrap();
        sqlx::query("SELECT entities FROM catalog_budget WHERE singleton FOR UPDATE")
            .execute(&mut *budget).await.unwrap();
        let processing = tokio::spawn({
            let worker = worker.clone();
            async move { worker.process(&claimed).await }
        });
        tokio::time::sleep(Duration::from_millis(2300)).await;
        budget.rollback().await.unwrap();
        processing.await.unwrap().unwrap();
        assert_eq!(mock_state.count(A).await,1,"contention must reuse the fetched page");
        let succeeded: (bool,i64) = sqlx::query_as(
            "SELECT NOT ready AND lease_token IS NULL AND attempts=0, \
             (SELECT count(*) FROM entities WHERE provider_id=$2) FROM jobs WHERE key=$1"
        ).bind(&page).bind(E).fetch_one(&pool).await.unwrap();
        assert_eq!(succeeded,(true,1));

        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let changed_document = serde_json::json!({
            "recording-count":1,"recordings":[{"id":E,"title":"Must Not Replace"}]
        });
        mock_state.reply_page(
            "recording",A,0,Reply::HeldDocument(started.clone(),release.clone(),changed_document.clone())
        ).await;
        sqlx::query("UPDATE jobs SET ready=true,due_at=now() WHERE key=$1")
            .bind(&page).execute(&pool).await.unwrap();
        set_lane(&pool,1).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        let processing = tokio::spawn({
            let worker = worker.clone();
            async move { worker.process(&claimed).await }
        });
        tokio::time::timeout(Duration::from_secs(3),started.notified()).await.unwrap();
        let replacement = Uuid::new_v4();
        sqlx::query("UPDATE jobs SET lease_token=$2,lease_until=now()+interval '5 minutes' WHERE key=$1")
            .bind(&page).bind(replacement).execute(&pool).await.unwrap();
        release.notify_one();
        processing.await.unwrap().unwrap();
        let reclaimed: (String,Option<Uuid>,bool) = sqlx::query_as(
            "SELECT (SELECT title FROM entities WHERE provider_id=$2),lease_token,ready \
             FROM jobs WHERE key=$1"
        ).bind(&page).bind(E).fetch_one(&pool).await.unwrap();
        assert_eq!(reclaimed,("Lease Fixture".into(),Some(replacement),true));

        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        mock_state.reply_page(
            "recording",A,0,Reply::HeldDocument(started.clone(),release.clone(),changed_document)
        ).await;
        sqlx::query("UPDATE jobs SET lease_token=NULL,lease_until='-infinity',ready=true,due_at=now() WHERE key=$1")
            .bind(&page).execute(&pool).await.unwrap();
        set_lane(&pool,1).await;
        let claimed = worker.claim().await.unwrap().unwrap();
        let processing = tokio::spawn({
            let worker = worker.clone();
            async move { worker.process(&claimed).await }
        });
        tokio::time::timeout(Duration::from_secs(3),started.notified()).await.unwrap();
        sqlx::query("UPDATE source_controls SET paused=true WHERE source='musicbrainz'")
            .execute(&pool).await.unwrap();
        release.notify_one();
        processing.await.unwrap().unwrap();
        let paused: (String,i32,bool,bool) = sqlx::query_as(
            "SELECT (SELECT title FROM entities WHERE provider_id=$2),attempts,NOT ready, \
             lease_token IS NULL FROM jobs WHERE key=$1"
        ).bind(&page).bind(E).fetch_one(&pool).await.unwrap();
        assert_eq!(paused,("Lease Fixture".into(),0,true,true));
        sqlx::query("UPDATE source_controls SET paused=false WHERE source='musicbrainz'")
            .execute(&pool).await.unwrap();
        sqlx::query(
            "UPDATE jobs SET lease_token=NULL,lease_until='-infinity',ready=true,due_at=now() WHERE key=$1",
        ).bind(&page).execute(&pool).await.unwrap();
        set_lane(&pool,1).await;
        let expired = worker.claim().await.unwrap().unwrap();
        let data = discography::parse_page(
            &serde_json::json!({"recording-count":1,"recordings":[{"id":E,"title":"Expired"}]}),
            &expired,
        ).unwrap();
        sqlx::query("UPDATE jobs SET lease_until=now()-interval '1 second' WHERE key=$1")
            .bind(&page).execute(&pool).await.unwrap();
        assert_eq!(
            discography::ingest_page(&worker,&expired,&data,false).await.unwrap(),
            IngestOutcome::LeaseLost
        );
        let untouched: (String,Option<Uuid>,i32) = sqlx::query_as(
            "SELECT (SELECT title FROM entities WHERE provider_id=$2),lease_token,attempts \
             FROM jobs WHERE key=$1"
        ).bind(&page).bind(E).fetch_one(&pool).await.unwrap();
        assert_eq!(untouched,("Lease Fixture".into(),Some(expired.token),0));
    }).await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn shared_artist_job_preserves_continuations_links_and_current_priority() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    mock.state
        .reply(
            A,
            Reply::Document(serde_json::json!({
                "id":A,
                "name":"Relations Fixture",
                "relations":[
                    {"url":{"resource":format!("https://open.spotify.com/artist/{SPOTIFY_B}")}},
                    {"url":{"resource":format!("https://open.spotify.com/track/{SPOTIFY_A}")}},
                    {"url":{"resource":format!("https://musicbrainz.org/recording/{B}")}}
                ]
            })),
        )
        .await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        let root = entity(&pool, "musicbrainz", "musicbrainz", "global", "artist", A).await;
        sqlx::query("UPDATE catalog_budget SET entities=1 WHERE singleton")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO source_metrics(source,entities,indexed) VALUES ('musicbrainz',1,0)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO entity_links(key,provider,kind,identifier,url,canonical_status) \
             VALUES ($1,'spotify','artist',$2,$3,'excluded')",
        )
        .bind(&root)
        .bind(SPOTIFY_B)
        .bind(format!("https://open.spotify.com/artist/{SPOTIFY_B}"))
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let albums = job(
            &pool,
            "mb-albums",
            &root,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "artist",
            A,
            0,
            false,
        )
        .await;
        let retained_token = Uuid::new_v4();
        sqlx::query(
            "UPDATE jobs SET priority=25,demand_priority=2,attempts=3,last_error='retained', \
             lease_token=$1,lease_until=clock_timestamp()+interval '1 hour' WHERE key=$2",
        )
        .bind(retained_token)
        .bind(&albums)
        .execute(&pool)
        .await
        .unwrap();
        let spotify = job(
            &pool,
            "spotify-lookup",
            &format!("spotify:global:artist:{SPOTIFY_A}"),
            "spotify",
            "open.spotify.com",
            "global",
            "artist",
            SPOTIFY_A,
            0,
            false,
        )
        .await;
        let claimed = worker.claim().await.unwrap().unwrap();
        sqlx::query("UPDATE jobs SET priority=40,demand_priority=30 WHERE key=$1")
            .bind(&claimed.key)
            .execute(&pool)
            .await
            .unwrap();
        worker.process(&claimed).await.unwrap();

        let album_state: (f64, f64, i32, Option<Uuid>, bool, bool, Option<String>) =
            sqlx::query_as(
                "SELECT priority,demand_priority,attempts,lease_token,NOT ready, \
                 due_at>now()+interval '12 hours',last_error FROM jobs WHERE key=$1",
            )
            .bind(&albums)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            album_state,
            (25.0, 15.0, 3, Some(retained_token), true, true, Some("retained".into()))
        );
        let songs: (f64, f64, bool, Option<Uuid>) = sqlx::query_as(
            "SELECT priority,demand_priority,ready,lease_token FROM jobs \
             WHERE key=$1 AND source='musicbrainz' AND host='musicbrainz.org'",
        )
        .bind(format!("mb-songs:{root}:0"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(songs, (20.0, 15.0, true, None));
        let linked_lookup: (f64, f64, bool) = sqlx::query_as(
            "SELECT priority,demand_priority,ready FROM jobs WHERE key=$1 \
             AND source='musicbrainz' AND host='musicbrainz.org'",
        )
        .bind(format!("mb-lookup:musicbrainz:global:song:{B}:0"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(linked_lookup, (5.0, 0.0, true));
        let spotify_state: (f64, bool) =
            sqlx::query_as("SELECT priority,ready FROM jobs WHERE key=$1")
                .bind(&spotify)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(spotify_state, (0.0, false));
        let root_state: (f64, f64, bool) = sqlx::query_as(
            "SELECT priority,demand_priority,NOT ready AND lease_token IS NULL FROM jobs WHERE key=$1",
        )
        .bind(&claimed.key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(root_state, (40.0, 0.0, true));

        let links: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT provider,identifier,canonical_status FROM entity_links WHERE key=$1 \
             ORDER BY provider,identifier",
        )
        .bind(&root)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            links,
            vec![
                ("musicbrainz".into(), B.into(), "unreviewed".into()),
                ("spotify".into(), SPOTIFY_A.into(), "unreviewed".into()),
                ("spotify".into(), SPOTIFY_B.into(), "excluded".into()),
            ]
        );
        let identities: Vec<String> = sqlx::query_scalar(
            "SELECT canonical_id FROM canonical_artists WHERE identity=ANY($1) ORDER BY identity",
        )
        .bind(vec![
            format!("musicbrainz:artist:{A}"),
            format!("spotify:artist:{SPOTIFY_A}"),
            format!("ytmusic:artist:{CHANNEL}"),
        ])
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(identities, vec![format!("musicbrainz:artist:{A}")]);
        let excluded_group: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM canonical_artists WHERE identity=$1)",
        )
        .bind(format!("spotify:artist:{SPOTIFY_B}"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!excluded_group);
        let revision: i64 = sqlx::query_scalar("SELECT revision FROM entities WHERE key=$1")
            .bind(&root)
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE jobs SET ready=true,due_at=clock_timestamp() WHERE key=$1")
            .bind(&claimed.key)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
        let repeat = worker.claim().await.unwrap().unwrap();
        worker.process(&repeat).await.unwrap();
        let unchanged: (i64, Option<Uuid>, f64, f64, i32) = sqlx::query_as(
            "SELECT (SELECT revision FROM entities WHERE key=$1),lease_token,priority, \
             demand_priority,attempts FROM jobs WHERE key=$2",
        )
        .bind(&root)
        .bind(&albums)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(unchanged, (revision, Some(retained_token), 25.0, 15.0, 3));
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn raw_cross_provider_links_do_not_merge_or_acknowledge_shared_artist_jobs() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let raw_spotify = format!("https://open.spotify.com/intl-us/artist/{SPOTIFY_A}?ref=public");
    let raw_youtube = format!("https://www.youtube.com/channel/{CHANNEL}");
    mock.state.reply(A,Reply::Document(serde_json::json!({
        "id":A,"name":"Evidence Artist",
        "relations":[
            {"url":{"resource":raw_spotify}},
            {"url":{"resource":raw_youtube}},
            {"url":{"resource":format!("https://open.spotify.com/artist/{SPOTIFY_B}?new=1")}},
            {"url":{"resource":"https://www.discogs.com/artist/123-fixture"}},
            {"url":{"resource":"https://www.wikidata.org/wiki/Q123"}}
        ]
    }))).await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        let root = entity(&pool,"musicbrainz","musicbrainz","global","artist",A).await;
        sqlx::query("UPDATE catalog_budget SET entities=1 WHERE singleton")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO source_metrics(source,entities,indexed) VALUES ('musicbrainz',1,0)")
            .execute(&pool).await.unwrap();
        let mb_identity = format!("musicbrainz:artist:{A}");
        let spotify_identity = format!("spotify:artist:{SPOTIFY_A}");
        let youtube_identity = format!("ytmusic:artist:{CHANNEL}");
        sqlx::query(
            "INSERT INTO canonical_artists(identity,canonical_id) \
             VALUES ($1,$1),($2,$2),($3,$3)"
        ).bind(&mb_identity).bind(&spotify_identity).bind(&youtube_identity)
         .execute(&pool).await.unwrap();
        let original_url = format!("https://open.spotify.com/artist/{SPOTIFY_B}?old=1");
        sqlx::query(
            "INSERT INTO entity_links(key,provider,kind,identifier,url,canonical_status,observed_at) \
             VALUES ($1,'spotify','artist',$2,$3,'accepted','2000-01-01 00:00:00+00')"
        ).bind(&root).bind(SPOTIFY_B).bind(&original_url).execute(&pool).await.unwrap();
        assert_eq!(priority(&pool,A).await.0,StatusCode::OK);
        let claimed = worker.claim().await.unwrap().unwrap();
        worker.process(&claimed).await.unwrap();

        let state: (i32,bool,bool,bool,Option<String>,i64,i64) = sqlx::query_as(
            "SELECT j.attempts,NOT j.ready,j.lease_token IS NULL, \
             j.due_at>now()+interval '23 hours',j.last_error, \
             (SELECT count(*) FROM jobs WHERE key=$2), \
             (SELECT count(*) FROM jobs WHERE key=$3) FROM jobs j WHERE j.key=$1"
        ).bind(&claimed.key).bind(format!("mb-albums:{root}:0"))
         .bind(format!("mb-songs:{root}:0")).fetch_one(&pool).await.unwrap();
        assert_eq!(state,(0,true,true,true,
            Some("MusicBrainz artist links require cross-provider policy review".into()),0,0));
        let groups: Vec<(String,String)> = sqlx::query_as(
            "SELECT identity,canonical_id FROM canonical_artists \
             WHERE identity=ANY($1) ORDER BY identity"
        ).bind(vec![mb_identity.clone(),spotify_identity.clone(),youtube_identity.clone()])
         .fetch_all(&pool).await.unwrap();
        assert_eq!(groups,vec![
            (mb_identity.clone(),mb_identity),
            (spotify_identity.clone(),spotify_identity),
            (youtube_identity.clone(),youtube_identity),
        ]);
        let links: Vec<(String,String,String,String)> = sqlx::query_as(
            "SELECT provider,identifier,url,canonical_status FROM entity_links \
             WHERE key=$1 ORDER BY provider,identifier"
        ).bind(&root).fetch_all(&pool).await.unwrap();
        assert_eq!(links,vec![
            ("discogs".into(),"123".into(),"https://www.discogs.com/artist/123-fixture".into(),"unreviewed".into()),
            ("spotify".into(),SPOTIFY_A.into(),raw_spotify,"unreviewed".into()),
            ("spotify".into(),SPOTIFY_B.into(),original_url,"accepted".into()),
            ("wikidata".into(),"Q123".into(),"https://www.wikidata.org/wiki/Q123".into(),"unreviewed".into()),
            ("ytmusic".into(),CHANNEL.into(),raw_youtube,"unreviewed".into()),
        ]);
        let timestamp_untouched: bool = sqlx::query_scalar(
            "SELECT observed_at='2000-01-01 00:00:00+00'::timestamptz FROM entity_links \
             WHERE key=$1 AND provider='spotify' AND identifier=$2"
        ).bind(root).bind(SPOTIFY_B).fetch_one(&pool).await.unwrap();
        assert!(timestamp_untouched);
    }).await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn malformed_continuation_rolls_back_the_artist_and_is_not_acknowledged() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let root = format!("musicbrainz:global:artist:{A}");
        let bad = job(
            &pool,
            "mb-songs",
            &root,
            "spotify",
            "open.spotify.com",
            "global",
            "artist",
            A,
            0,
            false,
        )
        .await;
        let claimed = worker.claim().await.unwrap().unwrap();
        worker.process(&claimed).await.unwrap();
        let state: (i32, Option<String>, i64, i64, i64, f64, bool) = sqlx::query_as(
            "SELECT j.attempts,j.last_error, \
             (SELECT count(*) FROM entities WHERE key=$2), \
             (SELECT count(*) FROM vector_outbox WHERE key=$2), \
             (SELECT count(*) FROM jobs WHERE key=$3), \
             (SELECT priority FROM jobs WHERE key=$4), \
             (SELECT NOT ready FROM jobs WHERE key=$4) FROM jobs j WHERE j.key=$1",
        )
        .bind(&claimed.key)
        .bind(&root)
        .bind(format!("mb-albums:{root}:0"))
        .bind(&bad)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            state,
            (
                1,
                Some("Conflicting catalog entity or continuation evidence".into()),
                0,
                0,
                0,
                0.0,
                true
            )
        );
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn legacy_identity_group_is_never_rewritten_or_partially_acknowledged() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    mock.state
        .reply(
            A,
            Reply::Document(serde_json::json!({
                "id":A,
                "name":"Legacy Group",
                "relations":[{"url":{"resource":format!("https://open.spotify.com/artist/{SPOTIFY_A}")}}]
            })),
        )
        .await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        let identity = format!("musicbrainz:artist:{A}");
        sqlx::query(
            "INSERT INTO canonical_artists(identity,canonical_id) \
             VALUES ($1,'legacy-group'),('apple:artist:123','legacy-group')",
        )
        .bind(&identity)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let claimed = worker.claim().await.unwrap().unwrap();
        worker.process(&claimed).await.unwrap();
        let result: (i32, i64, i64, i64, i64) = sqlx::query_as(
            "SELECT j.attempts, \
             (SELECT count(*) FROM entities WHERE key=$2), \
             (SELECT count(*) FROM entity_links WHERE key=$2), \
             (SELECT count(*) FROM jobs WHERE key=$3), \
             (SELECT count(*) FROM canonical_artists WHERE canonical_id='legacy-group') \
             FROM jobs j WHERE j.key=$1",
        )
        .bind(&claimed.key)
        .bind(&claimed.entity_key)
        .bind(format!("mb-albums:{}:0", claimed.entity_key))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(result, (0, 1, 1, 0, 2));
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn allowed_identity_with_legacy_origin_cannot_be_merged() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    mock.state
        .reply(
            A,
            Reply::Document(serde_json::json!({
                "id":A,
                "name":"Legacy Provenance",
                "relations":[{"url":{"resource":format!("https://open.spotify.com/artist/{SPOTIFY_A}")}}]
            })),
        )
        .await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        let legacy = entity(
            &pool,
            "spotify",
            "listenbrainz",
            "global",
            "artist",
            SPOTIFY_A,
        )
        .await;
        sqlx::query("UPDATE catalog_budget SET entities=1 WHERE singleton")
            .execute(&pool)
            .await
            .unwrap();
        let identity = format!("spotify:artist:{SPOTIFY_A}");
        sqlx::query("INSERT INTO canonical_artists(identity,canonical_id) VALUES ($1,$1)")
            .bind(&identity)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let claimed = worker.claim().await.unwrap().unwrap();
        worker.process(&claimed).await.unwrap();
        let result: (i32, i64, String, String, i64) = sqlx::query_as(
            "SELECT j.attempts,(SELECT count(*) FROM entities WHERE key=$2), \
             (SELECT origin FROM entities WHERE key=$3), \
             (SELECT canonical_id FROM canonical_artists WHERE identity=$4), \
             (SELECT count(*) FROM jobs WHERE key=$5) FROM jobs j WHERE j.key=$1",
        )
        .bind(&claimed.key)
        .bind(&claimed.entity_key)
        .bind(&legacy)
        .bind(&identity)
        .bind(format!("mb-songs:{}:0", claimed.entity_key))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(result, (0, 1, "listenbrainz".into(), identity, 0));
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn priority_worker_ingests_searches_idempotently_and_drains_on_shutdown() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let mock_state = mock.state.clone();
    mock_state
        .reply(A, Reply::Artist("Fixture Priority Artist"))
        .await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(5))));
    let worker = test_worker(&state, 10_000_000);
    let app = router(state);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (stop, stopped) = oneshot::channel::<()>();
        let service = tokio::spawn(crate::serve_until(listener, app, Some(worker), async {
            let _ = stopped.await;
        }));
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let add_priority = |id: &'static str| {
            let pool = pool.clone();
            async move { crate::update_priorities(&pool, &[id.to_owned()], &[]).await }
        };
        assert_eq!(add_priority(A).await.unwrap().added, 1);
        wait_for(|| async {
            let response = client
                .get(format!("{base}/v1/search?q=Fixture%20Priority&kind=artist&source=musicbrainz&mode=lexical"))
                .send()
                .await
                .unwrap();
            let body: Value = response.json().await.unwrap();
            body["results"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| row["provider_id"] == A && row["title"] == "Fixture Priority Artist")
            })
        })
        .await;
        let artist_key = format!("musicbrainz:global:artist:{A}");
        let job_key = format!("mb-lookup:{artist_key}:0");
        let (revision, outbox_revision): (i64, i64) = sqlx::query_as(
            "SELECT e.revision,o.revision FROM entities e JOIN vector_outbox o ON o.key=e.key WHERE e.key=$1",
        )
        .bind(&artist_key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(revision, outbox_revision);
        let metrics: (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT entities FROM catalog_budget WHERE singleton), \
             (SELECT entities FROM source_metrics WHERE source='musicbrainz'), \
             (SELECT indexed FROM source_metrics WHERE source='musicbrainz')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(metrics, (1, 1, 0));
        let identity: String = sqlx::query_scalar(
            "SELECT canonical_id FROM canonical_artists WHERE identity=$1",
        )
        .bind(format!("musicbrainz:artist:{A}"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(identity, format!("musicbrainz:artist:{A}"));

        assert_eq!(add_priority(A).await.unwrap().added, 0);
        assert_eq!(mock_state.count_resource("artist", A).await, 1);
        sqlx::query("UPDATE jobs SET due_at=clock_timestamp(),ready=true WHERE key=$1")
            .bind(&job_key)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE host_budgets SET next_at='-infinity' WHERE host='musicbrainz.org'")
            .execute(&pool)
            .await
            .unwrap();
        wait_for(|| async { mock_state.count_resource("artist", A).await == 2 }).await;
        wait_for(|| async {
            sqlx::query_scalar::<_, bool>(
                "SELECT NOT ready AND lease_token IS NULL AND due_at>now()+interval '6 days' FROM jobs WHERE key=$1",
            )
            .bind(&job_key)
            .fetch_one(&pool)
            .await
            .unwrap()
        })
        .await;
        let unchanged: (i64, i64, i64) = sqlx::query_as(
            "SELECT e.revision,o.revision,(SELECT entities FROM catalog_budget WHERE singleton) \
             FROM entities e JOIN vector_outbox o ON o.key=e.key WHERE e.key=$1",
        )
        .bind(&artist_key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(unchanged, (revision, revision, 1));

        sqlx::query("UPDATE source_controls SET paused=true WHERE source='musicbrainz'")
            .execute(&pool)
            .await
            .unwrap();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        mock_state
            .reply(B, Reply::Hold(started.clone(), release.clone()))
            .await;
        assert_eq!(add_priority(B).await.unwrap().added, 1);
        tokio::time::sleep(Duration::from_millis(650)).await;
        assert_eq!(mock_state.count(B).await, 0);
        let idle: bool = sqlx::query_scalar(
            "SELECT lease_token IS NULL AND ready FROM jobs WHERE key=$1",
        )
        .bind(format!("mb-lookup:musicbrainz:global:artist:{B}:0"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(idle);
        sqlx::query("UPDATE source_controls SET paused=false WHERE source='musicbrainz'")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE host_budgets SET next_at='-infinity' WHERE host='musicbrainz.org'")
            .execute(&pool)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let mut rival = pool.begin().await.unwrap();
        let host = sqlx::query(
            "SELECT host FROM host_budgets WHERE host='musicbrainz.org' FOR UPDATE SKIP LOCKED",
        )
        .fetch_optional(&mut *rival)
        .await
        .unwrap();
        assert!(host.is_none(), "the active HTTP request must retain its shared host lock");
        rival.rollback().await.unwrap();
        assert_eq!(add_priority(C).await.unwrap().added, 1);
        stop.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(!service.is_finished());
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), service)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let drained: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM entities WHERE key=$1)")
            .bind(format!("musicbrainz:global:artist:{B}"))
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(drained);
        let paced: bool = sqlx::query_scalar(
            "SELECT next_at>clock_timestamp() FROM host_budgets WHERE host='musicbrainz.org'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(paced);
        assert_eq!(mock_state.count(C).await, 0);
        let queued: bool = sqlx::query_scalar(
            "SELECT ready AND lease_token IS NULL FROM jobs WHERE key=$1",
        )
        .bind(format!("mb-lookup:musicbrainz:global:artist:{C}:0"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(queued);
        assert!(client.get(format!("{base}/healthz")).send().await.is_err());
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn shared_backoff_failure_retries_pause_and_dead_letter_are_fenced() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let mock_state = mock.state.clone();
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        let malformed = "not-a-uuid";
        let invalid_entity = format!("musicbrainz:global:artist:{malformed}");
        let invalid_job = job(
            &pool,
            "mb-lookup",
            &invalid_entity,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "artist",
            malformed,
            0,
            true,
        )
        .await;
        let wrong_page_entity = format!("musicbrainz:global:artist:{D}");
        let wrong_page = job(
            &pool,
            "mb-lookup",
            &wrong_page_entity,
            "musicbrainz",
            "musicbrainz.org",
            "global",
            "artist",
            D,
            1,
            true,
        )
        .await;
        let excluded_entity = "apple:us:artist:123";
        let excluded = job(
            &pool,
            "mb-lookup",
            excluded_entity,
            "apple",
            "musicbrainz.org",
            "us",
            "artist",
            "123",
            0,
            true,
        )
        .await;
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        sqlx::query("UPDATE source_controls SET paused=true WHERE source='musicbrainz'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(worker.claim().await.unwrap().is_none());
        sqlx::query("UPDATE source_controls SET paused=false WHERE source='musicbrainz'")
            .execute(&pool)
            .await
            .unwrap();

        mock_state
            .reply(A, Reply::Status(StatusCode::TOO_MANY_REQUESTS, "75"))
            .await;
        set_lane(&pool, 4).await;
        let first = worker.claim().await.unwrap().unwrap();
        assert_eq!(first.id, A);
        worker.process(&first).await.unwrap();
        let status: (i32, bool, bool, bool, f64, f64) = sqlx::query_as(
            "SELECT attempts,dead,ready,lease_token IS NULL, \
             extract(epoch FROM due_at-clock_timestamp())::float8, \
             (SELECT extract(epoch FROM next_at-clock_timestamp())::float8 \
              FROM host_budgets WHERE host='musicbrainz.org') FROM jobs WHERE key=$1",
        )
        .bind(&first.key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (status.0, status.1, status.2, status.3),
            (0, false, false, true)
        );
        assert!(status.4 > 73.0 && status.5 > 73.0);
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM entities WHERE key=$1)")
            .bind(&first.entity_key)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(!exists);
        sqlx::query("UPDATE jobs SET due_at=clock_timestamp(),ready=true WHERE key=$1")
            .bind(&first.key)
            .execute(&pool)
            .await
            .unwrap();
        assert!(worker.claim().await.unwrap().is_none());
        let mut budget = pool.begin().await.unwrap();
        extend_host(&mut budget, 60.0).await.unwrap();
        budget.commit().await.unwrap();
        let remaining: f64 = sqlx::query_scalar(
            "SELECT extract(epoch FROM next_at-clock_timestamp())::float8 \
             FROM host_budgets WHERE host='musicbrainz.org'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(remaining > 73.0);

        set_lane(&pool, 4).await;
        mock_state.reply(A, Reply::Artist("Retry Artist")).await;
        let retry = worker.claim().await.unwrap().unwrap();
        worker.process(&retry).await.unwrap();
        let stored: String = sqlx::query_scalar("SELECT title FROM entities WHERE key=$1")
            .bind(&retry.entity_key)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, "Retry Artist");

        assert_eq!(priority(&pool, B).await.0, StatusCode::OK);
        let dead_key = format!("mb-lookup:musicbrainz:global:artist:{B}:0");
        sqlx::query("UPDATE jobs SET attempts=7 WHERE key=$1")
            .bind(&dead_key)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
        mock_state.reply(B, Reply::WrongId).await;
        let bad = worker.claim().await.unwrap().unwrap();
        worker.process(&bad).await.unwrap();
        let dead: (i32, bool, bool, Option<String>) = sqlx::query_as(
            "SELECT attempts,dead,lease_token IS NULL,last_error FROM jobs WHERE key=$1",
        )
        .bind(&dead_key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            dead,
            (8, true, true, Some("MusicBrainz artist ID mismatch".into()))
        );
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM entities WHERE key=$1)")
            .bind(&bad.entity_key)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(!exists);

        assert_eq!(priority(&pool, C).await.0, StatusCode::OK);
        set_lane(&pool, 4).await;
        let paused = worker.claim().await.unwrap().unwrap();
        assert_eq!(paused.id, C);
        sqlx::query("UPDATE source_controls SET paused=true WHERE source='musicbrainz'")
            .execute(&pool)
            .await
            .unwrap();
        worker.process(&paused).await.unwrap();
        assert_eq!(mock_state.count(C).await, 0);
        let paused_row: (i32, bool, bool) =
            sqlx::query_as("SELECT attempts,ready,lease_token IS NULL FROM jobs WHERE key=$1")
                .bind(&paused.key)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(paused_row, (0, false, true));
        for key in [invalid_job, wrong_page, excluded] {
            let untouched: bool = sqlx::query_scalar(
                "SELECT lease_token IS NULL AND attempts=0 AND ready FROM jobs WHERE key=$1",
            )
            .bind(key)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert!(untouched);
        }
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn reclaimed_or_expired_lease_cannot_ingest_or_acknowledge() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let mock_state = mock.state.clone();
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let job = worker.claim().await.unwrap().unwrap();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        mock_state.reply(A, Reply::Hold(started.clone(), release.clone())).await;
        let active = {
            let worker = worker.clone();
            let job = job.clone();
            tokio::spawn(async move { worker.process(&job).await })
        };
        tokio::time::timeout(Duration::from_secs(2), started.notified()).await.unwrap();
        let replacement = Uuid::new_v4();
        sqlx::query(
            "UPDATE jobs SET lease_token=$1,lease_until=clock_timestamp()+interval '5 minutes' WHERE key=$2",
        )
        .bind(replacement)
        .bind(&job.key)
        .execute(&pool)
        .await
        .unwrap();
        release.notify_one();
        active.await.unwrap().unwrap();
        let retained: (Option<Uuid>, i64, i64) = sqlx::query_as(
            "SELECT lease_token,(SELECT count(*) FROM entities WHERE key=$2), \
             (SELECT count(*) FROM vector_outbox WHERE key=$2) FROM jobs WHERE key=$1",
        )
        .bind(&job.key)
        .bind(&job.entity_key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(retained, (Some(replacement), 0, 0));

        sqlx::query(
            "UPDATE jobs SET lease_token=$1,lease_until=clock_timestamp()+interval '5 minutes' WHERE key=$2",
        )
        .bind(job.token)
        .bind(&job.key)
        .execute(&pool)
        .await
        .unwrap();
        let mut budget_lock = pool.begin().await.unwrap();
        sqlx::query("SELECT entities FROM catalog_budget WHERE singleton FOR UPDATE")
            .execute(&mut *budget_lock)
            .await
            .unwrap();
        let blocked = {
            let worker = worker.clone();
            let job = job.clone();
            tokio::spawn(async move {
                worker
                    .ingest_with_retry(
                        &job,
                        &Fetched::Artist(Artist {
                            title: "Blocked".into(),
                            genres: vec![],
                            links: vec![],
                        }),
                        false,
                    )
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(2300)).await;
        tokio::time::timeout(
            Duration::from_secs(1),
            sqlx::query("UPDATE jobs SET lease_token=$1 WHERE key=$2")
                .bind(replacement)
                .bind(&job.key)
                .execute(&pool),
        )
        .await
        .expect("ingestion must not lock the job before the budget")
        .unwrap();
        budget_lock.commit().await.unwrap();
        assert_eq!(
            blocked.await.unwrap().unwrap(),
            IngestOutcome::LeaseLost
        );

        sqlx::query(
            "UPDATE jobs SET lease_token=$1,attempts=1,lease_until=clock_timestamp()+interval '5 minutes' WHERE key=$2",
        )
        .bind(job.token)
        .bind(&job.key)
        .execute(&pool)
        .await
        .unwrap();
        let artist = Artist {
            title: "Stale".into(),
            genres: vec![],
            links: vec![],
        };
        assert_eq!(
            worker.ingest(&job, &artist).await.unwrap(),
            IngestOutcome::LeaseLost
        );
        assert!(!worker
            .finish_failure(&job, "stale", 1.0, false)
            .await
            .unwrap());
        let attempts: i32 = sqlx::query_scalar("SELECT attempts FROM jobs WHERE key=$1")
            .bind(&job.key)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(attempts, 1);

        sqlx::query("UPDATE jobs SET lease_token=$1,attempts=0,lease_until=clock_timestamp()-interval '1 second' WHERE key=$2")
            .bind(job.token)
            .bind(&job.key)
            .execute(&pool)
            .await
            .unwrap();
        let artist = Artist { title: "Expired".into(), genres: vec![], links: vec![] };
        assert_eq!(worker.ingest(&job, &artist).await.unwrap(), IngestOutcome::LeaseLost);
        assert!(!worker.finish_failure(&job, "expired", 1.0, false).await.unwrap());
        let untouched: (Option<Uuid>, i32, i64) = sqlx::query_as(
            "SELECT lease_token,attempts,(SELECT count(*) FROM entities WHERE key=$2) FROM jobs WHERE key=$1",
        )
        .bind(&job.key)
        .bind(&job.entity_key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(untouched, (Some(job.token), 0, 0));
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn admission_quality_metrics_and_outbox_follow_catalog_contract() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let mock_state = mock.state.clone();
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 100);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        sqlx::query("UPDATE catalog_budget SET entities=100 WHERE singleton")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let full = worker.claim().await.unwrap().unwrap();
        worker.process(&full).await.unwrap();
        let rejected: (i32, Option<String>, i64, i64) = sqlx::query_as(
            "SELECT attempts,last_error,(SELECT count(*) FROM entities WHERE key=$2), \
             (SELECT count(*) FROM vector_outbox WHERE key=$2) FROM jobs WHERE key=$1",
        )
        .bind(&full.key)
        .bind(&full.entity_key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rejected, (1, Some("Catalog capacity reached".into()), 0, 0));
        let budget: i64 = sqlx::query_scalar("SELECT entities FROM catalog_budget WHERE singleton")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(budget, 100);

        let existing = entity(&pool, "musicbrainz", "musicbrainz", "global", "artist", B).await;
        sqlx::query(
            "UPDATE entities SET quality=0,title='Earlier',artist='Earlier', \
             document='artist | Earlier | Earlier',indexed_revision=revision WHERE key=$1",
        )
        .bind(&existing)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE catalog_budget SET entities=1 WHERE singleton")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO source_metrics(source,entities,indexed) VALUES ('musicbrainz',1,1)")
            .execute(&pool)
            .await
            .unwrap();
        let lease = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO vector_outbox(key,revision,lease_token,lease_until,attempts,dead,last_error) \
             SELECT key,revision,$2,clock_timestamp()+interval '5 minutes',7,true,'old failure' \
             FROM entities WHERE key=$1",
        )
        .bind(&existing)
        .bind(lease)
        .execute(&pool)
        .await
        .unwrap();
        let before: i64 = sqlx::query_scalar("SELECT revision FROM entities WHERE key=$1")
            .bind(&existing)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(priority(&pool, B).await.0, StatusCode::OK);
        set_lane(&pool, 4).await;
        mock_state.reply(B, Reply::Artist("Upgraded Artist")).await;
        let upgrade = worker.claim().await.unwrap().unwrap();
        assert_eq!(upgrade.id, B);
        worker.process(&upgrade).await.unwrap();
        let row = sqlx::query(
            "SELECT e.quality,e.title,e.revision,e.indexed_revision,o.revision AS outbox_revision, \
             o.lease_token,o.attempts,o.dead,o.last_error \
             FROM entities e JOIN vector_outbox o ON o.key=e.key WHERE e.key=$1",
        )
        .bind(&existing)
        .fetch_one(&pool)
        .await
        .unwrap();
        let revision: i64 = row.get("revision");
        assert_eq!(row.get::<i32, _>("quality"), 1);
        assert_eq!(row.get::<String, _>("title"), "Upgraded Artist");
        assert!(revision > before);
        assert_eq!(row.get::<Option<i64>, _>("indexed_revision"), Some(before));
        assert_eq!(row.get::<i64, _>("outbox_revision"), revision);
        assert_eq!(row.get::<Option<Uuid>, _>("lease_token"), Some(lease));
        assert_eq!(row.get::<i32, _>("attempts"), 0);
        assert!(!row.get::<bool, _>("dead"));
        assert_eq!(row.get::<Option<String>, _>("last_error"), None);
        let metrics: (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT entities FROM catalog_budget WHERE singleton), \
             entities,indexed FROM source_metrics WHERE source='musicbrainz'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(metrics, (1, 1, 0));
        sqlx::query("UPDATE jobs SET ready=true,due_at=clock_timestamp() WHERE key=$1")
            .bind(&upgrade.key)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
        let repeat = worker.claim().await.unwrap().unwrap();
        worker.process(&repeat).await.unwrap();
        let unchanged: (i64, i64, Option<Uuid>) = sqlx::query_as(
            "SELECT e.revision,o.revision,o.lease_token FROM entities e \
             JOIN vector_outbox o ON o.key=e.key WHERE e.key=$1",
        )
        .bind(&existing)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(unchanged, (revision, revision, Some(lease)));

        // The current schema only permits quality 0 or 1; simulate a future
        // higher-quality record without weakening the production schema.
        sqlx::query("ALTER TABLE entities DROP CONSTRAINT entities_quality_check")
            .execute(&pool)
            .await
            .unwrap();
        let higher_revision: i64 = sqlx::query_scalar(
            "UPDATE entities SET quality=2,title='Higher Quality',artist='Higher Quality', \
             document='artist | Higher Quality | Higher Quality', \
             revision=nextval('entity_revision'),indexed_revision=NULL WHERE key=$1 RETURNING revision",
        )
        .bind(&existing)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE vector_outbox SET revision=$2 WHERE key=$1")
            .bind(&existing)
            .bind(higher_revision)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE jobs SET ready=true,due_at=clock_timestamp() WHERE key=$1")
            .bind(&upgrade.key)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
        let lower_quality = worker.claim().await.unwrap().unwrap();
        worker.process(&lower_quality).await.unwrap();
        let higher: (i32, String, i64, i64, Option<Uuid>) = sqlx::query_as(
            "SELECT e.quality,e.title,e.revision,o.revision,o.lease_token FROM entities e \
             JOIN vector_outbox o ON o.key=e.key WHERE e.key=$1",
        )
        .bind(&existing)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            higher,
            (2, "Higher Quality".into(), higher_revision, higher_revision, Some(lease))
        );

        let other = entity(&pool, "musicbrainz", "listenbrainz", "global", "artist", C).await;
        let other_revision: i64 = sqlx::query_scalar("SELECT revision FROM entities WHERE key=$1")
            .bind(&other)
            .fetch_one(&pool)
            .await
            .unwrap();
        let other_job = job(
            &pool, "mb-lookup", &other, "musicbrainz", "musicbrainz.org", "global", "artist", C,
            0, true,
        )
        .await;
        sqlx::query("UPDATE jobs SET priority=100 WHERE key=$1")
            .bind(&other_job)
            .execute(&pool)
            .await
            .unwrap();
        set_lane(&pool, 4).await;
        let conflicting = worker.claim().await.unwrap().unwrap();
        assert_eq!(conflicting.key, other_job);
        worker.process(&conflicting).await.unwrap();
        let preserved: (String, i64, i32, Option<String>, i64) = sqlx::query_as(
            "SELECT e.origin,e.revision,j.attempts,j.last_error, \
             (SELECT count(*) FROM vector_outbox WHERE key=e.key) \
             FROM entities e JOIN jobs j ON j.entity_key=e.key WHERE e.key=$1",
        )
        .bind(&other)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            preserved,
            (
                "listenbrainz".into(),
                other_revision,
                1,
                Some("Conflicting catalog entity or continuation evidence".into()),
                0,
            )
        );
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn lease_expiring_during_ingestion_rolls_back_every_write() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let job = worker.claim().await.unwrap().unwrap();
        sqlx::raw_sql(
            "CREATE FUNCTION slow_entity_insert() RETURNS trigger LANGUAGE plpgsql AS $$ \
             BEGIN PERFORM pg_sleep(1.2); RETURN NEW; END $$; \
             CREATE TRIGGER slow_entity_insert BEFORE INSERT ON entities \
             FOR EACH ROW EXECUTE FUNCTION slow_entity_insert();",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE jobs SET lease_until=clock_timestamp()+interval '1 second' WHERE key=$1",
        )
        .bind(&job.key)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            worker
                .ingest(
                    &job,
                    &Artist {
                        title: "Must Roll Back".into(),
                        genres: vec![],
                        links: vec![],
                    },
                )
                .await
                .unwrap(),
            IngestOutcome::LeaseLost
        );
        let state: (i64, i64, i64, i64, i64, Option<Uuid>) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM entities WHERE key=$2), \
             (SELECT count(*) FROM vector_outbox WHERE key=$2), \
             (SELECT count(*) FROM canonical_artists), \
             (SELECT count(*) FROM source_metrics), \
             (SELECT entities FROM catalog_budget WHERE singleton),lease_token \
             FROM jobs WHERE key=$1",
        )
        .bind(&job.key)
        .bind(&job.entity_key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, (0, 0, 0, 0, 0, Some(job.token)));
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn budget_lock_timeout_keeps_http_alive_and_retries_the_owned_job() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let mock_state = mock.state.clone();
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let app = router(state);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let mut budget = pool.begin().await.unwrap();
        sqlx::query("SELECT entities FROM catalog_budget WHERE singleton FOR UPDATE")
            .execute(&mut *budget)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (stop, stopped) = oneshot::channel::<()>();
        let service = tokio::spawn(crate::serve_until(listener, app, Some(worker), async {
            let _ = stopped.await;
        }));
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        wait_for(|| async { mock_state.count_resource("artist", A).await == 1 }).await;
        tokio::time::sleep(Duration::from_millis(2400)).await;
        assert!(!service.is_finished());
        assert_eq!(
            client
                .get(format!("{base}/healthz"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        budget.commit().await.unwrap();
        let key = format!("mb-lookup:musicbrainz:global:artist:{A}:0");
        wait_for(|| async {
            sqlx::query_scalar::<_, bool>(
                "SELECT NOT ready AND lease_token IS NULL AND due_at>now()+interval '6 days' \
                 FROM jobs WHERE key=$1",
            )
            .bind(&key)
            .fetch_one(&pool)
            .await
            .unwrap()
        })
        .await;
        let attempts: i32 = sqlx::query_scalar("SELECT attempts FROM jobs WHERE key=$1")
            .bind(&key)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(attempts, 0);
        assert_eq!(
            mock_state.count_resource("artist", A).await,
            1,
            "retry the fetched data"
        );
        let found: Value = client
            .get(format!(
                "{base}/v1/search?q=Fixture%20Artist&kind=artist&source=musicbrainz&mode=lexical"
            ))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(found["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["provider_id"] == A));
        stop.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), service)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn host_deadline_contention_retains_the_shared_lock_and_provider_backoff() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    mock.state
        .reply(A, Reply::Status(StatusCode::TOO_MANY_REQUESTS, "75"))
        .await;
    let mock_state = mock.state.clone();
    let state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    let worker = test_worker(&state, 10_000_000);
    let app = router(state);
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        assert_eq!(priority(&pool, A).await.0, StatusCode::OK);
        let lock_key = (Uuid::new_v4().as_u128() % (i64::MAX as u128)) as i64;
        sqlx::raw_sql(&format!(
            "CREATE FUNCTION hold_host_extension() RETURNS trigger LANGUAGE plpgsql AS $$ \
             BEGIN IF OLD.next_at <> '-infinity'::timestamptz THEN \
             PERFORM pg_advisory_xact_lock({lock_key}::bigint); END IF; RETURN NEW; END $$; \
             CREATE TRIGGER hold_host_extension BEFORE UPDATE ON host_budgets \
             FOR EACH ROW EXECUTE FUNCTION hold_host_extension();"
        ))
        .execute(&pool)
        .await
        .unwrap();
        let mut advisory = pool.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(lock_key)
            .execute(&mut *advisory)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (stop, stopped) = oneshot::channel::<()>();
        let service = tokio::spawn(crate::serve_until(listener, app, Some(worker), async {
            let _ = stopped.await;
        }));
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        wait_for(|| async { mock_state.count(A).await == 1 }).await;
        tokio::time::sleep(Duration::from_millis(2400)).await;
        assert!(!service.is_finished());
        assert_eq!(
            client
                .get(format!("{base}/healthz"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let mut rival = pool.begin().await.unwrap();
        let row = sqlx::query(
            "SELECT host FROM host_budgets WHERE host='musicbrainz.org' FOR UPDATE SKIP LOCKED",
        )
        .fetch_optional(&mut *rival)
        .await
        .unwrap();
        assert!(row.is_none(), "deadline retries must retain the host lock");
        rival.rollback().await.unwrap();
        advisory.commit().await.unwrap();
        let key = format!("mb-lookup:musicbrainz:global:artist:{A}:0");
        wait_for(|| async {
            sqlx::query_scalar::<_, bool>(
                "SELECT NOT ready AND lease_token IS NULL AND due_at>now()+interval '70 seconds' \
                 FROM jobs WHERE key=$1",
            )
            .bind(&key)
            .fetch_one(&pool)
            .await
            .unwrap()
        })
        .await;
        let state: (i32, Option<String>, bool) = sqlx::query_as(
            "SELECT j.attempts,j.last_error, \
             (SELECT next_at>now()+interval '70 seconds' FROM host_budgets \
              WHERE host='musicbrainz.org') FROM jobs j WHERE j.key=$1",
        )
        .bind(&key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            state,
            (0, Some("MusicBrainz upstream backoff".into()), true)
        );
        stop.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), service)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn migrated_queue_plans_use_indexable_transaction_stable_due_bounds() {
    let fixture = Fixture::new().await;
    let pool = fixture.pool.clone();
    let outcome = tokio::spawn(async move {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,page,source,host,ready,due_at) \
             SELECT 'fixture:'||n,'mb-lookup','musicbrainz:global:artist:'||$1,'global','artist',$1,0, \
             'musicbrainz','musicbrainz.org',n%2=0, \
             CASE WHEN n<=2 THEN now()-interval '1 minute' ELSE now()+interval '1 day' END \
             FROM generate_series(1,4000) n",
        )
        .bind(A)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query("ANALYZE jobs")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("SET LOCAL enable_seqscan=off")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("SET LOCAL enable_bitmapscan=off")
            .execute(&mut *tx)
            .await
            .unwrap();
        for (name, query) in [
            ("promotion", promotion_query()),
            ("candidate", candidate_query(0, false)),
        ] {
            let explain = format!("EXPLAIN (COSTS OFF) {query}");
            let prepared = sqlx::query_as(&explain).bind(ID_PATTERN);
            let prepared = if name == "candidate" {
                prepared
                    .bind(None::<String>)
                    .bind(None::<String>)
                    .bind(None::<f64>)
            } else {
                prepared
            };
            let rows: Vec<(String,)> = prepared.fetch_all(&mut *tx).await.unwrap();
            let plan = rows
                .iter()
                .map(|row| row.0.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                plan.lines()
                    .any(|line| line.contains("Index Cond:") && line.contains("due_at <= now()")),
                "{name} did not use an index range for due_at:\n{plan}"
            );
            if name == "candidate" {
                assert!(plan.contains("lease_until <= now()"), "{plan}");
            }
            assert!(!plan.contains("clock_timestamp()"), "{plan}");
        }
        tx.rollback().await.unwrap();
    })
    .await;
    fixture.cleanup().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn worker_database_failure_stops_the_http_server() {
    let fixture = Fixture::new().await;
    let mock = Mock::start().await;
    let mut state = fixture.state(Some(mock.provider(Duration::from_secs(2))));
    state.write_database = Some(fixture.read.clone());
    let worker = test_worker(&state, 10_000_000);
    let app = router(state);
    let outcome = tokio::spawn(async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            crate::serve_until(listener, app, Some(worker), std::future::pending()),
        )
        .await
        .unwrap();
        assert!(matches!(result, Err(crate::ServiceError::Worker(_))));
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
    })
    .await;
    mock.stop().await;
    fixture.cleanup().await;
    outcome.unwrap();
}
