use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use tower::ServiceExt;

pub(crate) const BASELINE: &str = include_str!("../migrations/0000_init.sql");

pub(crate) fn is_fixture_database(database: Option<&str>) -> bool {
    let Some(database) = database else {
        return false;
    };
    let unique = database
        .strip_prefix("mint_catalog_rs_test_")
        .is_some_and(|suffix| {
            suffix.len() == 32
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        });
    database == "mint_catalog_rs_test" || unique
}

pub(crate) fn assert_fixture_database(database: Option<&str>) {
    assert!(is_fixture_database(database), "invalid fixture database");
}

pub(crate) struct IsolatedMirrorDatabase {
    admin: PgPool,
    name: String,
    pub(crate) options: PgConnectOptions,
}

impl IsolatedMirrorDatabase {
    pub(crate) async fn create() -> Self {
        let url = std::env::var("MINT_CATALOG_RS_TEST_DATABASE_URL").expect("test database URL");
        let options = PgConnectOptions::from_str(&url).unwrap();
        assert_eq!(options.get_host(), "127.0.0.1");
        assert_fixture_database(options.get_database());
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await
            .unwrap();
        let name = format!("mint_catalog_rs_test_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE DATABASE {name} TEMPLATE template0"))
            .execute(&admin)
            .await
            .unwrap();
        Self {
            admin,
            options: options.database(&name),
            name,
        }
    }

    pub(crate) async fn cleanup(self) {
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .execute(&self.admin)
            .await
            .unwrap();
        self.admin.close().await;
    }
}

async fn request(app: Router, uri: &str, auth: bool) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder().uri(uri);
    if auth {
        request = request.header("authorization", format!("Bearer {}", "t".repeat(40)));
    }
    let response = app
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn actual_catalog_schema_supports_read_only_search_detail_and_bridge() {
    let url = std::env::var("MINT_CATALOG_RS_TEST_DATABASE_URL").expect("test database URL");
    let options = PgConnectOptions::from_str(&url).unwrap();
    assert_eq!(options.get_host(), "127.0.0.1");
    assert_fixture_database(options.get_database());

    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&admin)
        .await
        .unwrap();
    let schema = format!("mint_catalog_rs_contract_{pid}");
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let fixture = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone().options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    sqlx::raw_sql(BASELINE).execute(&fixture).await.unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO entities
          (key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
        SELECT 'musicbrainz:global:'||kind||':'||id, 'musicbrainz','musicbrainz',1,'global',
               kind,id,title,'Fixture Artist','',ARRAY[]::text[],
               'https://musicbrainz.org/'||resource||'/'||id,title||' Fixture Artist'
        FROM (VALUES
          ('artist','11111111-1111-4111-8111-111111111111','artist','Fixture Artist'),
          ('album','22222222-2222-4222-8222-222222222222','release-group','Fixture Album'),
          ('song','33333333-3333-4333-8333-333333333333','recording','Fixture Song'),
          ('song','44444444-4444-4444-8444-444444444444','recording','Fixture Song Two')
        ) AS fixture(kind,id,resource,title);
        INSERT INTO edges(source,target,relation) VALUES
          ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222',
           'musicbrainz:global:artist:11111111-1111-4111-8111-111111111111','artist'),
          ('musicbrainz:global:song:33333333-3333-4333-8333-333333333333',
           'musicbrainz:global:album:22222222-2222-4222-8222-222222222222','album'),
          ('musicbrainz:global:song:44444444-4444-4444-8444-444444444444',
           'musicbrainz:global:album:22222222-2222-4222-8222-222222222222','album');
        "#,
    )
    .execute(&fixture)
    .await
    .unwrap();
    let read_only = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options.options([
            ("search_path", schema.as_str()),
            ("default_transaction_read_only", "on"),
        ]))
        .await
        .unwrap();
    let mut state = AppState::new(None).unwrap();
    state.database = Some(read_only.clone());
    state.write_database = Some(fixture.clone());
    let router = app_with_bridge(state, Some("t".repeat(40))).unwrap();

    assert_eq!(
        request(router.clone(), "/readyz", false).await.0,
        StatusCode::OK
    );
    let (status, search) = request(
        router.clone(),
        "/v1/search?q=fixture&kind=album&mode=lexical",
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(search["results"][0]["title"], "Fixture Album");
    let (status, detail) = request(
        router.clone(),
        "/v1/entities/musicbrainz:global:album:22222222-2222-4222-8222-222222222222",
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["entity"]["title"], "Fixture Album");
    let artist_uri = "/v1/artists/11111111-1111-4111-8111-111111111111/albums";
    assert_eq!(
        request(router.clone(), artist_uri, false).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, albums) = request(router.clone(), artist_uri, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        albums["items"][0]["id"],
        "22222222-2222-4222-8222-222222222222"
    );
    let songs_uri = "/v1/albums/22222222-2222-4222-8222-222222222222/recordings?limit=1";
    let (status, songs) = request(router.clone(), songs_uri, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(songs["next_cursor"], "33333333-3333-4333-8333-333333333333");
    let (status, songs) = request(
        router.clone(),
        &format!("{songs_uri}&after=33333333-3333-4333-8333-333333333333"),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        songs["items"][0]["id"],
        "44444444-4444-4444-8444-444444444444"
    );
    assert!(songs["next_cursor"].is_null());

    let id = "11111111-1111-4111-8111-111111111111".to_owned();
    assert_eq!(
        crate::update_priorities(&fixture, std::slice::from_ref(&id), &[])
            .await
            .unwrap(),
        crate::PriorityResult {
            added: 1,
            removed: 0
        }
    );
    assert_eq!(
        crate::update_priorities(&fixture, std::slice::from_ref(&id), &[])
            .await
            .unwrap(),
        crate::PriorityResult {
            added: 0,
            removed: 0
        }
    );
    assert_eq!(
        crate::update_priorities(&fixture, &[], std::slice::from_ref(&id))
            .await
            .unwrap(),
        crate::PriorityResult {
            added: 0,
            removed: 1
        }
    );
    assert_eq!(
        crate::update_priorities(
            &fixture,
            std::slice::from_ref(&id),
            std::slice::from_ref(&id),
        )
        .await,
        Err(crate::PriorityError::InvalidBatch)
    );

    read_only.close().await;
    fixture.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
