use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use tower::ServiceExt;

async fn request(app: Router, uri: &str) -> (StatusCode, serde_json::Value) {
    let response = app
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn actual_schema_rejects_grouping_and_never_attributes_cross_provider_links() {
    let url = std::env::var("MINT_CATALOG_RS_TEST_DATABASE_URL").expect("test database URL");
    let options = PgConnectOptions::from_str(&url).unwrap();
    assert_eq!(options.get_host(), "127.0.0.1");
    crate::real_schema_tests::assert_fixture_database(options.get_database());
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .unwrap();
    let schema = format!("mint_grouping_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let db = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options.options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    sqlx::raw_sql(real_schema_tests::BASELINE)
        .execute(&db)
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO entities (key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
        SELECT source||':'||country||':'||kind||':'||id,source,origin,1,country,kind,id,
               'Shared title','Artist','',ARRAY[]::text[],
               CASE WHEN source='musicbrainz'
                    THEN 'https://musicbrainz.org/'||CASE kind WHEN 'song' THEN 'recording' ELSE kind END||'/'||id
                    ELSE 'https://example.test/'||id END,'shared'
        FROM (VALUES
          ('spotify','spotify','global','artist','ABCDEFGHIJKLMNOPQRSTUV'),
          ('musicbrainz','musicbrainz','global','artist','11111111-1111-4111-8111-111111111111'),
          ('soundcloud','soundcloud','global','artist','sc1'),
          ('ytmusic','ytmusic','global','artist','UCabcdefghijklmnopqrstuv'),
          ('spotify','ytmusic','gb','artist','ABCDEFGHIJKLMNOPQRSTUV'),
          ('spotify','apple','global','artist','excluded'),
          ('apple','apple','global','artist','excluded'),
          ('spotify','spotify','global','song','abcdefghijklmnopqrstuv'),
          ('musicbrainz','musicbrainz','global','song','22222222-2222-4222-8222-222222222222')
        ) v(source,origin,country,kind,id);
        INSERT INTO canonical_artists(identity,canonical_id) VALUES
          ('spotify:artist:ABCDEFGHIJKLMNOPQRSTUV','legacy'),
          ('musicbrainz:artist:11111111-1111-4111-8111-111111111111','legacy');
        INSERT INTO canonical_songs(identity,canonical_id) VALUES
          ('spotify:song:abcdefghijklmnopqrstuv','legacy'),
          ('musicbrainz:song:22222222-2222-4222-8222-222222222222','legacy');
        INSERT INTO entity_links(key,provider,kind,identifier,url,canonical_status) VALUES
          ('musicbrainz:global:artist:11111111-1111-4111-8111-111111111111','spotify','artist','ABCDEFGHIJKLMNOPQRSTUV','https://open.spotify.com/artist/ABCDEFGHIJKLMNOPQRSTUV','accepted'),
          ('musicbrainz:global:artist:11111111-1111-4111-8111-111111111111','apple','artist','excluded','https://example.test','accepted'),
          ('musicbrainz:global:artist:11111111-1111-4111-8111-111111111111','soundcloud','artist','sc1','https://soundcloud.com/sc1','excluded'),
          ('musicbrainz:global:song:22222222-2222-4222-8222-222222222222','spotify','song','abcdefghijklmnopqrstuv','https://open.spotify.com/track/abcdefghijklmnopqrstuv','accepted');
        "#,
    )
    .execute(&db)
    .await
    .unwrap();
    let mut state = AppState::new(None).unwrap();
    state.database = Some(db.clone());
    let router = app(state);

    for kind in ["artist", "song"] {
        let (status, _) = request(
            router.clone(),
            &format!("/v1/search?q=shared&kind={kind}&group_artists=true"),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let (status, rows) = request(router.clone(), "/v1/search?q=shared&kind=artist&limit=50").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rows["group_artists"], false);
    assert_eq!(rows["source_scope"], "musicbrainz");
    assert_eq!(rows["results"].as_array().unwrap().len(), 1);
    assert!(rows["results"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r.get("canonical_id").is_none()));
    let (_, page) = request(router.clone(), "/v1/search?q=shared&kind=song&limit=1").await;
    assert_eq!(page["has_more"], false);
    let (status, filtered) = request(
        router.clone(),
        "/v1/search?q=shared&kind=song&source=spotify&country=us&limit=1",
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(filtered["code"], "spotify_unconfigured");

    for (key, canonical) in [
        (
            "musicbrainz:global:artist:11111111-1111-4111-8111-111111111111",
            "musicbrainz:artist:11111111-1111-4111-8111-111111111111",
        ),
        (
            "musicbrainz:global:song:22222222-2222-4222-8222-222222222222",
            "musicbrainz:song:22222222-2222-4222-8222-222222222222",
        ),
    ] {
        let (status, detail) = request(router.clone(), &format!("/v1/entities/{key}")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(detail["canonical_id"], canonical);
        assert_eq!(detail["providers"].as_array().unwrap().len(), 1);
        assert!(detail["links"].as_array().unwrap().is_empty());
    }
    for key in [
        "spotify:global:artist:ABCDEFGHIJKLMNOPQRSTUV",
        "spotify:gb:artist:ABCDEFGHIJKLMNOPQRSTUV",
    ] {
        let (status, body) = request(router.clone(), &format!("/v1/entities/{key}")).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["code"], "provider_unavailable");
    }
    db.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}
