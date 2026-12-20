use super::*;
use axum::http::{header, StatusCode};
use serde_json::Value;
use tokio::{net::TcpListener, task::JoinHandle};

const SONG: &str = "11111111-1111-4111-8111-111111111111";
const ARTIST: &str = "33333333-3333-4333-8333-333333333333";
const MIXED: &str = "44444444-4444-4444-8444-444444444444";
const SPOOFED: &str = "55555555-5555-4555-8555-555555555555";
const BAD_URL: &str = "66666666-6666-4666-8666-666666666666";
const MISSING: &str = "77777777-7777-4777-8777-777777777777";

struct HttpCatalog {
    address: std::net::SocketAddr,
    task: JoinHandle<()>,
    client: reqwest::Client,
}

impl Drop for HttpCatalog {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl HttpCatalog {
    async fn start(state: AppState) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app(state)).await.unwrap() });
        Self {
            address,
            task,
            client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap(),
        }
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let response = self
            .client
            .get(format!("http://{}{path}", self.address))
            .send()
            .await
            .unwrap();
        let status = response.status();
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = response.bytes().await.unwrap();
        assert!(body.len() <= 1_000_000);
        (status, serde_json::from_slice(&body).unwrap())
    }
}

#[tokio::test]
async fn unsupported_provider_requests_never_touch_database_or_provider() {
    let database = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let database_url = format!(
        "postgres://fixture@{}/unused",
        database.local_addr().unwrap()
    );
    let mut state = AppState::new(None).unwrap();
    state.database = Some(PgPoolOptions::new().connect_lazy(&database_url).unwrap());
    let catalog = HttpCatalog::start(state).await;
    for source in ["soundcloud", "ytmusic", "apple", "deezer"] {
        let (status, body) = catalog
            .get(&format!("/v1/search?q=shared&source={source}"))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{source}");
        assert_eq!(
            body["code"],
            if source == "ytmusic" {
                "ytmusic_disabled"
            } else {
                "provider_unavailable"
            }
        );
        let (status, body) = catalog
            .get(&format!("/v1/entities/{source}:global:song:example"))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{source}");
        assert_eq!(body["code"], "provider_unavailable");
    }
    let (status, body) = catalog
        .get("/v1/search?q=shared&source=ytmusic&kind=song&country=global")
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["code"], "ytmusic_disabled");
    let (status, _) = catalog
        .get("/v1/search?q=shared&source=ytmusic&kind=song&country=us")
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, body) = catalog
        .get("/v1/search?q=shared&source=spotify&kind=song&country=us")
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["code"], "spotify_unconfigured");
    let (status, body) = catalog
        .get("/v1/entities/spotify:us:song:ABCDEFGHIJKLMNOPQRSTUV")
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["code"], "provider_unavailable");
    assert!(
        tokio::time::timeout(Duration::from_millis(100), database.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn postgres_router_exposes_only_musicbrainz_provenance_without_mutating_rows() {
    let url = std::env::var("MINT_CATALOG_RS_TEST_DATABASE_URL").expect("test database URL");
    let options = PgConnectOptions::from_str(&url).unwrap();
    assert_eq!(options.get_host(), "127.0.0.1");
    crate::real_schema_tests::assert_fixture_database(options.get_database());
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .unwrap();
    let schema = format!("mint_provider_isolation_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let database = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options.options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    sqlx::raw_sql(real_schema_tests::BASELINE)
        .execute(&database)
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO entities
          (key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
        VALUES
          ('musicbrainz:global:song:11111111-1111-4111-8111-111111111111','musicbrainz','musicbrainz',1,'global','song','11111111-1111-4111-8111-111111111111','Shared Song','Shared Artist','',ARRAY[]::text[],'https://musicbrainz.org/recording/11111111-1111-4111-8111-111111111111','shared'),
          ('musicbrainz:global:song:22222222-2222-4222-8222-222222222222','musicbrainz','musicbrainz',1,'global','song','22222222-2222-4222-8222-222222222222','Shared Other','Shared Artist','',ARRAY[]::text[],'https://musicbrainz.org/recording/22222222-2222-4222-8222-222222222222','shared'),
          ('musicbrainz:global:artist:33333333-3333-4333-8333-333333333333','musicbrainz','musicbrainz',1,'global','artist','33333333-3333-4333-8333-333333333333','Shared Artist','Shared Artist','',ARRAY[]::text[],'https://musicbrainz.org/artist/33333333-3333-4333-8333-333333333333','shared'),
          ('musicbrainz:global:song:44444444-4444-4444-8444-444444444444','musicbrainz','listenbrainz',0,'global','song','44444444-4444-4444-8444-444444444444','Forbidden Mixed','Forbidden','',ARRAY[]::text[],'https://musicbrainz.org/recording/44444444-4444-4444-8444-444444444444','shared'),
          ('musicbrainz:global:song:55555555-5555-4555-8555-555555555555','spotify','spotify',1,'global','song','ABCDEFGHIJKLMNOPQRSTUV','Forbidden Spoof','Forbidden','',ARRAY[]::text[],'https://open.spotify.com/track/ABCDEFGHIJKLMNOPQRSTUV','shared'),
          ('musicbrainz:global:song:66666666-6666-4666-8666-666666666666','musicbrainz','musicbrainz',1,'global','song','66666666-6666-4666-8666-666666666666','Bad URL','Artist','',ARRAY[]::text[],'https://open.spotify.com/track/ABCDEFGHIJKLMNOPQRSTUV','badurl'),
          ('spotify:global:song:ABCDEFGHIJKLMNOPQRSTUV','spotify','spotify',1,'global','song','ABCDEFGHIJKLMNOPQRSTUV','Forbidden Spotify','Forbidden','',ARRAY[]::text[],'https://open.spotify.com/track/ABCDEFGHIJKLMNOPQRSTUV','shared'),
          ('soundcloud:global:song:sc1','soundcloud','soundcloud',1,'global','song','sc1','Forbidden SoundCloud','Forbidden','',ARRAY[]::text[],'https://soundcloud.com/sc1','shared'),
          ('ytmusic:global:song:yt1','ytmusic','ytmusic',1,'global','song','yt1','Forbidden catalog song','Forbidden','',ARRAY[]::text[],'https://music.youtube.com/watch?v=yt1','shared'),
          ('apple:global:song:a1','apple','apple',1,'global','song','a1','Forbidden Apple','Forbidden','',ARRAY[]::text[],'https://example.test/a1','shared');
        INSERT INTO edges(source,target,relation) VALUES
          ('musicbrainz:global:song:11111111-1111-4111-8111-111111111111','musicbrainz:global:artist:33333333-3333-4333-8333-333333333333','artist'),
          ('musicbrainz:global:song:11111111-1111-4111-8111-111111111111','musicbrainz:global:song:44444444-4444-4444-8444-444444444444','album'),
          ('musicbrainz:global:song:11111111-1111-4111-8111-111111111111','spotify:global:song:ABCDEFGHIJKLMNOPQRSTUV','album');
        INSERT INTO entity_links(key,provider,kind,identifier,url,canonical_status) VALUES
          ('musicbrainz:global:song:11111111-1111-4111-8111-111111111111','spotify','song','ABCDEFGHIJKLMNOPQRSTUV','https://open.spotify.com/track/ABCDEFGHIJKLMNOPQRSTUV','accepted'),
          ('musicbrainz:global:song:11111111-1111-4111-8111-111111111111','soundcloud','song','sc1','https://soundcloud.com/sc1','accepted');
        INSERT INTO canonical_songs(identity,canonical_id) VALUES
          ('musicbrainz:song:11111111-1111-4111-8111-111111111111','legacy'),
          ('spotify:song:ABCDEFGHIJKLMNOPQRSTUV','legacy');
        INSERT INTO entity_annotations(key,metadata) VALUES
          ('musicbrainz:global:song:11111111-1111-4111-8111-111111111111',
           '{"discovery_source":"musicbrainz_dump","external_provider":"spotify"}');
        "#,
    )
    .execute(&database)
    .await
    .unwrap();
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM entities")
        .fetch_one(&database)
        .await
        .unwrap();
    let mut state = AppState::new(None).unwrap();
    state.database = Some(database.clone());
    let catalog = HttpCatalog::start(state).await;

    let (status, page) = catalog
        .get("/v1/search?q=shared&kind=song&limit=1&mode=lexical")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["source_scope"], "musicbrainz");
    assert_eq!(page["results"].as_array().unwrap().len(), 1);
    assert_eq!(page["results"][0]["source"], "musicbrainz");
    assert_eq!(page["results"][0]["origin"], "musicbrainz");
    assert!(page["results"][0]["popularity"].is_null());
    assert_eq!(page["has_more"], true);

    for suffix in ["", "&source=musicbrainz"] {
        let (status, page) = catalog
            .get(&format!("/v1/search?q=shared&kind=song&limit=50{suffix}"))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["source_scope"], "musicbrainz");
        let rows = page["results"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows
            .iter()
            .all(|row| row["source"] == "musicbrainz" && row["origin"] == "musicbrainz"));
        assert!(!page.to_string().contains("Forbidden"));
        assert!(!page.to_string().contains("spotify"));
    }
    let (status, empty) = catalog.get("/v1/search?q=nomatch&kind=song").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty["source_scope"], "musicbrainz");
    assert!(empty["results"].as_array().unwrap().is_empty());

    let (status, detail) = catalog
        .get(&format!("/v1/entities/musicbrainz:global:song:{SONG}"))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["entity"]["source"], "musicbrainz");
    assert_eq!(detail["entity"]["origin"], "musicbrainz");
    assert!(detail["entity"]["popularity"].is_null());
    assert_eq!(detail["canonical_id"], format!("musicbrainz:song:{SONG}"));
    assert_eq!(detail["providers"].as_array().unwrap().len(), 1);
    assert!(detail["links"].as_array().unwrap().is_empty());
    assert_eq!(detail["edges"].as_array().unwrap().len(), 1);
    assert_eq!(
        detail["edges"][0]["target"],
        format!("musicbrainz:global:artist:{ARTIST}")
    );
    assert!(!detail.to_string().contains("spotify"));
    assert!(!detail.to_string().contains("Forbidden"));

    for (source, id) in [
        ("soundcloud", "sc1"),
        ("ytmusic", "yt1"),
        ("apple", "a1"),
        ("deezer", "missing"),
    ] {
        let (status, body) = catalog
            .get(&format!("/v1/search?q=shared&source={source}"))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{source}");
        assert_eq!(
            body["code"],
            if source == "ytmusic" {
                "ytmusic_disabled"
            } else {
                "provider_unavailable"
            }
        );
        let (status, body) = catalog
            .get(&format!("/v1/entities/{source}:global:song:{id}"))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{source}");
        assert_eq!(body["code"], "provider_unavailable");
    }
    for id in [MIXED, SPOOFED, BAD_URL] {
        let (status, body) = catalog
            .get(&format!("/v1/entities/musicbrainz:global:song:{id}"))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{id}");
        assert_eq!(body["code"], "provider_unavailable");
    }
    let (status, _) = catalog
        .get(&format!("/v1/entities/musicbrainz:global:song:{MISSING}"))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = catalog.get("/v1/search?q=badurl").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    sqlx::query("UPDATE entities SET document='shared badurl' WHERE key=$1")
        .bind(format!("musicbrainz:global:song:{BAD_URL}"))
        .execute(&database)
        .await
        .unwrap();
    let (status, _) = catalog.get("/v1/search?q=shared&kind=song&limit=2").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    sqlx::query("UPDATE entities SET document='badurl' WHERE key=$1")
        .bind(format!("musicbrainz:global:song:{BAD_URL}"))
        .execute(&database)
        .await
        .unwrap();
    let song_key = format!("musicbrainz:global:song:{SONG}");
    sqlx::query(
        "INSERT INTO entity_links(key,provider,kind,identifier,url,canonical_status) \
         VALUES ($1,'musicbrainz','song',$2,'https://open.spotify.com/track/ABCDEFGHIJKLMNOPQRSTUV','accepted')",
    )
    .bind(&song_key)
    .bind(MISSING)
    .execute(&database)
    .await
    .unwrap();
    let (status, _) = catalog.get(&format!("/v1/entities/{song_key}")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    sqlx::query(
        "DELETE FROM entity_links WHERE key=$1 AND provider='musicbrainz' AND identifier=$2",
    )
    .bind(&song_key)
    .bind(MISSING)
    .execute(&database)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE entity_annotations SET metadata=metadata || \
         '{\"landing_url\":\"https://open.spotify.com/track/ABCDEFGHIJKLMNOPQRSTUV\"}'::jsonb \
         WHERE key=$1",
    )
    .bind(&song_key)
    .execute(&database)
    .await
    .unwrap();
    let (status, _) = catalog.get(&format!("/v1/entities/{song_key}")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (status, _) = catalog
        .get("/v1/search?q=shared&source=apple%27%20OR%20TRUE")
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM entities")
        .fetch_one(&database)
        .await
        .unwrap();
    assert_eq!(after, before);
    drop(catalog);
    database.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
