use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use tower::ServiceExt;

const TOKEN: &str = "01234567890123456789012345678901";

async fn request(app: Router, body: &str, auth: bool) -> (StatusCode, serde_json::Value) {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/v1/demand")
        .header("content-type", "application/json");
    if auth {
        builder = builder.header("authorization", format!("Bearer {TOKEN}"));
    }
    let response = app
        .oneshot(builder.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

fn state(pool: Option<PgPool>) -> AppState {
    AppState {
        musicbrainz: None,
        database: pool.clone(),
        write_database: pool,
        search_slots: Arc::new(tokio::sync::Semaphore::new(8)),
    }
}

#[tokio::test]
async fn opt_in_auth_rate_and_bounds() {
    let old = app_with_tokens(state(None), None, Some(TOKEN.into())).unwrap();
    assert_eq!(request(old, "{}", true).await.0, StatusCode::NOT_FOUND);
    assert!(app_with_demand(state(None), None, Some(TOKEN.into()), true).is_err());
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://unused@127.0.0.1/unused")
        .unwrap();
    let app = app_with_demand(state(Some(pool)), None, Some(TOKEN.into()), true).unwrap();
    assert_eq!(
        request(app.clone(), "{}", false).await.0,
        StatusCode::UNAUTHORIZED
    );
    let duplicate = Request::builder()
        .method("POST")
        .uri("/v1/demand")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(duplicate).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let too_many = serde_json::json!({"signals": vec![serde_json::json!({"type":"search","query":"abc"}); 51]});
    assert_eq!(
        request(app.clone(), &too_many.to_string(), true).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        request(
            app.clone(),
            r#"{"signals":[{"type":"search","query":"x"}]}"#,
            true
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for _ in 0..118 {
        assert_eq!(
            request(app.clone(), "{}", true).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        request(app, "{}", true).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn actual_schema_demand_atomicity_and_provenance() {
    let url = std::env::var("MINT_CATALOG_RS_TEST_DATABASE_URL").expect("test database URL");
    let options = PgConnectOptions::from_str(&url).unwrap();
    assert_eq!(options.get_host(), "127.0.0.1");
    crate::real_schema_tests::assert_fixture_database(options.get_database());
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .unwrap();
    let schema = format!("mint_demand_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options.options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    sqlx::raw_sql(real_schema_tests::BASELINE)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(r#"
        INSERT INTO entities(key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
        VALUES
        ('musicbrainz:global:artist:11111111-1111-4111-8111-111111111111','musicbrainz','musicbrainz',1,'global','artist','11111111-1111-4111-8111-111111111111','Straße','Straße','',ARRAY[]::text[],'https://musicbrainz.org/artist/11111111-1111-4111-8111-111111111111','Straße STRASSE'),
        ('musicbrainz:global:song:22222222-2222-4222-8222-222222222222','musicbrainz','musicbrainz',1,'global','song','22222222-2222-4222-8222-222222222222','Café','Straße','',ARRAY[]::text[],'https://musicbrainz.org/recording/22222222-2222-4222-8222-222222222222','Café cafe Straße'),
        ('musicbrainz:global:artist:33333333-3333-4333-8333-333333333333','musicbrainz','listenbrainz',1,'global','artist','33333333-3333-4333-8333-333333333333','Straße','Straße','',ARRAY[]::text[],'x','Straße STRASSE'),
        ('musicbrainz:global:album:44444444-4444-4444-8444-444444444444','musicbrainz','listenbrainz',1,'global','album','44444444-4444-4444-8444-444444444444','Lunar','Straße','',ARRAY[]::text[],'x','Lunar Straße'),
        ('musicbrainz:global:album:55555555-5555-4555-8555-555555555555','musicbrainz','musicbrainz',1,'global','album','55555555-5555-4555-8555-555555555555','Solar','Straße','',ARRAY[]::text[],'x','Solar Straße');
    "#).execute(&pool).await.unwrap();
    let app = app_with_demand(state(Some(pool.clone())), None, Some(TOKEN.into()), true).unwrap();
    let batch = r#"{"signals":[{"type":"search","query":"  STRAẞE   café  "},{"type":"search","query":"strasse café"},{"type":"artist","artist":"Straße"},{"type":"recording","title":"Café","artist":"Straße"},{"type":"play","title":"Café","artist":"Straße","count":8}]}"#;
    let (status, body) = request(app.clone(), batch, true).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["queued"], 7);
    let jobs: Vec<(String, String, f64)> =
        sqlx::query_as("SELECT task,provider_id,priority FROM jobs ORDER BY key")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(jobs.len(), 7);
    assert!(jobs
        .iter()
        .any(|(task, id, p)| task == "mb-search" && id == "strasse café" && *p == 95.0));
    assert!(jobs
        .iter()
        .any(|(task, id, p)| task == "mb-search" && id == "café strasse" && *p == 100.0));
    assert!(jobs
        .iter()
        .all(|(_, id, _)| id != "33333333-3333-4333-8333-333333333333"));
    let album_batch = r#"{"signals":[{"type":"album","title":"Lunar","artist":"Straße"},{"type":"album","title":"Solar","artist":"Straße"},{"type":"album","title":"Solar","artist":"Straße"},{"type":"search","query":"lunar strasse"},{"type":"artist","artist":"Straße"}]}"#;
    let (status, body) = request(app.clone(), album_batch, true).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["queued"], 7);
    let (priority, demand_priority): (f64, f64) = sqlx::query_as(
        "SELECT priority,demand_priority FROM jobs WHERE task='mb-search' AND provider_id='lunar strasse'",
    ).fetch_one(&pool).await.unwrap();
    assert_eq!((priority, demand_priority), (95.0, 95.0));
    let album_search: (f64, f64) = sqlx::query_as(
        "SELECT priority,demand_priority FROM jobs WHERE task='mb-search' AND provider_id='solar strasse'",
    ).fetch_one(&pool).await.unwrap();
    assert_eq!(album_search, (90.0, 90.0));
    let album_key = "mb-lookup:musicbrainz:global:album:55555555-5555-4555-8555-555555555555:0";
    let album: (String, String, String, String, String, i32, f64, f64) = sqlx::query_as(
        "SELECT entity_key,provider_id,country,source,host,page,priority,demand_priority FROM jobs WHERE key=$1 AND task='mb-lookup' AND kind='album'"
    ).bind(album_key).fetch_one(&pool).await.unwrap();
    assert_eq!(
        album,
        (
            "musicbrainz:global:album:55555555-5555-4555-8555-555555555555".into(),
            "55555555-5555-4555-8555-555555555555".into(),
            "global".into(),
            "musicbrainz".into(),
            "musicbrainz.org".into(),
            0,
            90.0,
            90.0
        )
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM jobs WHERE kind='album'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    let album_lease = Uuid::new_v4();
    sqlx::query("UPDATE jobs SET lease_token=$1,lease_until=now()+interval '1 hour',ready=false,due_at=now()+interval '1 day' WHERE task='mb-search' AND provider_id='lunar strasse'")
        .bind(album_lease).execute(&pool).await.unwrap();
    let root_lease = Uuid::new_v4();
    sqlx::query("UPDATE jobs SET lease_token=$2,lease_until=now()+interval '1 hour',ready=false,due_at=now()+interval '1 day',priority=10,demand_priority=5 WHERE key=$1")
        .bind(album_key).bind(root_lease).execute(&pool).await.unwrap();
    assert_eq!(
        request(app.clone(), album_batch, true).await.0,
        StatusCode::ACCEPTED
    );
    assert!(sqlx::query_scalar::<_, bool>("SELECT lease_token=$1 AND NOT ready AND due_at>now() FROM jobs WHERE task='mb-search' AND provider_id='lunar strasse'")
        .bind(album_lease).fetch_one(&pool).await.unwrap());
    assert!(sqlx::query_scalar::<_, bool>("SELECT lease_token=$2 AND NOT ready AND due_at>now() AND priority=90 AND demand_priority=90 FROM jobs WHERE key=$1")
        .bind(album_key).bind(root_lease).fetch_one(&pool).await.unwrap());
    sqlx::query("UPDATE jobs SET dead=true WHERE key=$1")
        .bind(album_key)
        .execute(&pool)
        .await
        .unwrap();
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, body) = request(app.clone(), r#"{"signals":[{"type":"search","query":"not persisted"},{"type":"album","title":"Solar","artist":"Straße"}]}"#, true).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["detail"], "Metadata database unavailable");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        before
    );
    sqlx::query("UPDATE jobs SET dead=false WHERE key=$1")
        .bind(album_key)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE jobs SET host='forged.example' WHERE key=$1")
        .bind(album_key)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        request(
            app.clone(),
            r#"{"signals":[{"type":"album","title":"Solar","artist":"Straße"}]}"#,
            true
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    sqlx::query("UPDATE jobs SET host='musicbrainz.org' WHERE key=$1")
        .bind(album_key)
        .execute(&pool)
        .await
        .unwrap();
    let (status, body) = request(
        app.clone(),
        r#"{"signals":[{"type":"album","title":"Solar","artist":"Someone Else"}]}"#,
        true,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["queued"], 1);
    sqlx::query("UPDATE entities SET key='forged-album-key' WHERE provider_id='55555555-5555-4555-8555-555555555555'")
        .execute(&pool).await.unwrap();
    assert_eq!(
        request(
            app.clone(),
            r#"{"signals":[{"type":"album","title":"Solar","artist":"Straße"}]}"#,
            true
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    sqlx::query("UPDATE entities SET key='musicbrainz:global:album:55555555-5555-4555-8555-555555555555' WHERE provider_id='55555555-5555-4555-8555-555555555555'")
        .execute(&pool).await.unwrap();
    for body in [
        r#"{"signals":[{"type":"album"}]}"#,
        r#"{"signals":[{"type":"album","title":"  ","artist":"Straße"}]}"#,
        r#"{"signals":[{"type":"album","title":"x"}]}"#,
    ] {
        assert_eq!(
            request(app.clone(), body, true).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    let song_key = "mb-lookup:musicbrainz:global:song:22222222-2222-4222-8222-222222222222:0";
    let lease = Uuid::new_v4();
    sqlx::query("UPDATE jobs SET lease_token=$2,lease_until=now()+interval '1 hour',ready=false,due_at=now()+interval '1 day' WHERE key=$1")
        .bind(song_key).bind(lease).execute(&pool).await.unwrap();
    assert_eq!(
        request(
            app.clone(),
            r#"{"signals":[{"type":"recording","title":"Café","artist":"Straße"}]}"#,
            true
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let unchanged: bool = sqlx::query_scalar(
        "SELECT lease_token=$2 AND NOT ready AND due_at>now() FROM jobs WHERE key=$1",
    )
    .bind(song_key)
    .bind(lease)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(unchanged);
    sqlx::query("UPDATE jobs SET lease_token=NULL,lease_until='-infinity',ready=false,due_at=now()+interval '2 days' WHERE provider_id='café strasse' AND task='mb-search'")
        .execute(&pool).await.unwrap();
    assert_eq!(
        request(
            app.clone(),
            r#"{"signals":[{"type":"recording","title":"Café","artist":"Straße"}]}"#,
            true
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    assert!(sqlx::query_scalar::<_, bool>("SELECT ready AND due_at<=now() FROM jobs WHERE provider_id='café strasse' AND task='mb-search'")
        .fetch_one(&pool).await.unwrap());
    sqlx::query("UPDATE jobs SET dead=true WHERE key=$1")
        .bind(song_key)
        .execute(&pool)
        .await
        .unwrap();
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, _) = request(app.clone(), r#"{"signals":[{"type":"search","query":"brand new"},{"type":"recording","title":"Café","artist":"Straße"}]}"#, true).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        before
    );
    use sha2::{Digest, Sha256};
    let mut keys = ["first unique", "second unique"].map(|term| {
        let digest = format!("{:x}", Sha256::digest(term.as_bytes()));
        (format!("mb-search:global:song:{}", &digest[..32]), term)
    });
    keys.sort();
    sqlx::query("INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,source,host) VALUES ($1,'mb-search',NULL,'global','song','forged','musicbrainz','musicbrainz.org')")
        .bind(&keys[1].0).execute(&pool).await.unwrap();
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    let batch = serde_json::json!({"signals": [
        {"type":"search","query":keys[0].1}, {"type":"search","query":keys[1].1}
    ]});
    assert_eq!(
        request(app.clone(), &batch.to_string(), true).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        before
    );
    sqlx::query("UPDATE entities SET key='forged-artist-key' WHERE provider_id='11111111-1111-4111-8111-111111111111'")
        .execute(&pool).await.unwrap();
    assert_eq!(
        request(
            app.clone(),
            r#"{"signals":[{"type":"artist","artist":"Straße"}]}"#,
            true
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        request(
            app,
            r#"{"signals":[{"type":"search","query":"x","count":1000001}]}"#,
            true
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
