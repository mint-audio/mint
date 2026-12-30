use super::*;
use anyhow::{ensure, Context, Result};
use futures_util::FutureExt;
use sqlx::postgres::PgConnectOptions;
use std::{
    io::Write,
    panic::AssertUnwindSafe,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use tower::ServiceExt;

const USER_A: &str = "10000000-0000-4000-8000-000000000001";
const USER_B: &str = "10000000-0000-4000-8000-000000000002";
const USER_C: &str = "10000000-0000-4000-8000-000000000003";
const USER_DISABLED: &str = "10000000-0000-4000-8000-000000000004";
const TRACK_A: &str = "20000000-0000-4000-8000-000000000001";
const TRACK_B: &str = "20000000-0000-4000-8000-000000000002";
const TRACK_ACQUIRED: &str = "20000000-0000-4000-8000-000000000003";
const TRACK_SOLO: &str = "20000000-0000-4000-8000-000000000004";
const IMPORT_A: &str = "30000000-0000-4000-8000-000000000001";
const IMPORT_B: &str = "30000000-0000-4000-8000-000000000002";
const FIXED: &str = "30000000-0000-4000-8000-000000000003";
const SMART: &str = "30000000-0000-4000-8000-000000000004";
const ARTIST: &str = "Björk %_\\ Co";
const DEVICE: &str = "11111111-1111-4111-8111-111111111111";

fn fixture_state(db: PgPool, acquired: bool) -> State {
    State {
        db,
        redis: redis::Client::open("redis://127.0.0.1/").unwrap(),
        media: Endpoint::from_static("http://127.0.0.1:50051").connect_lazy(),
        music_dir: "/synthetic/music".into(),
        acquired_dir: acquired.then(|| "/synthetic/acquired".into()),
        browser_origins: Arc::new(vec!["https://allowed.example".into()]),
        password_slots: Arc::new(Semaphore::new(1)),
        login_slots: Arc::new(Semaphore::new(1)),
        stream_slots: Arc::new(Semaphore::new(1)),
        artwork_slots: Arc::new(Semaphore::new(1)),
        dummy_hash: Arc::new(String::new()),
        browser_audio: false,
        browser_queue: false,
        browser_auth: false,
        browser_auth_policy: browser_auth::BrowserAuthPolicy::default(),
        public_library: false,
        trust_proxy: false,
        programs: Default::default(),
        stem: None,
        links: Default::default(),
    }
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

async fn seed(pool: &PgPool, native_token: &str) -> Result<()> {
    sqlx::raw_sql(&format!(
        "INSERT INTO users(id,email,name,password_hash,status) VALUES \
         ('{USER_A}','a@example.invalid','A','x','active'),\
         ('{USER_B}','b@example.invalid','B','x','active'),\
         ('{USER_C}','c@example.invalid','C','x','active'),\
         ('{USER_DISABLED}','disabled@example.invalid','Disabled','x','disabled')"
    ))
    .execute(pool)
    .await?;
    for (token, user, age, agent) in [
        ("browser-a", USER_A, "1 hour", "browser"),
        ("browser-b", USER_B, "1 hour", "browser"),
        ("browser-c", USER_C, "1 hour", "browser"),
        ("browser-revoke", USER_A, "1 hour", "browser"),
        ("browser-expired", USER_A, "-1 hour", "browser"),
        ("browser-disabled", USER_DISABLED, "1 hour", "browser"),
        (
            native_token,
            USER_A,
            "1 hour",
            "native:11111111-1111-4111-8111-111111111111:test",
        ),
    ] {
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+$3::text::interval,$4)")
            .bind(hash(token)).bind(Uuid::parse_str(user)?).bind(age).bind(agent).execute(pool).await?;
    }
    sqlx::query(
        "INSERT INTO tracks(id,title,artist,album,codec,existing_codec,year,duration_sec,stage,existing_library_key,existing_file_path,file_path,ready_at) VALUES \
         ($1,'Café Alpha',$5,'First','FLAC',NULL,2020,12,'ready','mint-fs:alpha.flac','/synthetic/music/alpha.flac',NULL,'2024-01-01'),\
         ($2,'Café Beta',$5,'First',NULL,'flac',2021,14,'analyzing','mint-fs:beta.flac','/synthetic/music/beta.flac',NULL,'2024-01-02'),\
         ($3,'Only acquired','Other Artist','Second',NULL,NULL,2019,22,'ready',NULL,NULL,'/synthetic/acquired/only.opus','2024-01-03'),\
         ($4,'Solo','Other Artist',NULL,NULL,NULL,NULL,NULL,'ready','mint-fs:solo.mp3','/synthetic/music/solo.mp3',NULL,'2024-01-04'),\
         ('20000000-0000-4000-8000-000000000005','Traversal',$5,'First',NULL,NULL,NULL,NULL,'ready','mint-fs:../escape.mp3','/synthetic/music/../escape.mp3',NULL,now()),\
         ('20000000-0000-4000-8000-000000000006','Bad override',$5,'First',NULL,NULL,NULL,NULL,'ready','mint-fs:override.mp3','/synthetic/music/override.mp3','/elsewhere.mp3',now()),\
         ('20000000-0000-4000-8000-000000000007','Bad extension',$5,'First',NULL,NULL,NULL,NULL,'ready','mint-fs:bad.txt','/synthetic/music/bad.txt',NULL,now()),\
         ('20000000-0000-4000-8000-000000000008','Queued',$5,'First',NULL,NULL,NULL,NULL,'queued','mint-fs:queued.mp3','/synthetic/music/queued.mp3',NULL,now()),\
         ('20000000-0000-4000-8000-000000000009','Acquired traversal',$5,'First',NULL,NULL,NULL,NULL,'ready',NULL,NULL,'/synthetic/acquired/../escape.mp3',now()),\
         ('20000000-0000-4000-8000-000000000010','Long component',$5,'First',NULL,NULL,NULL,NULL,'ready',NULL,NULL,'/synthetic/acquired/'||repeat('x',256)||'.mp3',now())",
    )
    .bind(Uuid::parse_str(TRACK_A)?)
    .bind(Uuid::parse_str(TRACK_B)?)
    .bind(Uuid::parse_str(TRACK_ACQUIRED)?)
    .bind(Uuid::parse_str(TRACK_SOLO)?)
    .bind(ARTIST)
    .execute(pool)
    .await?;
    sqlx::query("INSERT INTO track_analysis(track_id,result) VALUES($1,$3::jsonb),($2,$3::jsonb)")
        .bind(Uuid::parse_str(TRACK_A)?)
        .bind(Uuid::parse_str(TRACK_B)?)
        .bind(r#"{"classification":{"genres":[{"name":"Rock","subgenre":"Dream Pop"}],"moods":[{"name":"Chill"}],"voiceInstrumental":{"label":"Vocal"}},"tempo":{"bpm":120},"key":{"camelot":"8A","name":"A minor"}}"#)
        .execute(pool).await?;
    let profile = json!({
        "artistType":"Group",
        "area":"Iceland",
        "biography":"historical private biography",
        "biographyUrl":"https://example.invalid/private",
        "relatedArtists":[
            {"name":"MusicBrainz artist","musicBrainzArtistId":DEVICE,"source":"musicbrainz"},
            {"name":"ListenBrainz artist","musicBrainzArtistId":DEVICE,"source":"listenbrainz"}
        ],
        "listenCount":123,
        "listenerCount":45,
        "unavailableSources":[],
        "dormantLegacy":{"secret":"do not expose"}
    });
    sqlx::query("INSERT INTO artist_metadata(artist_name,status,musicbrainz_artist_id,profile,fetched_at) VALUES($1,'ready',$2,$3::jsonb,'2024-01-01T00:00:00Z')")
        .bind(ARTIST).bind(DEVICE).bind(profile.to_string()).execute(pool).await?;
    sqlx::raw_sql(&format!(
        "INSERT INTO user_tracks(user_id,track_id,origin) VALUES \
         ('{USER_A}','{TRACK_A}','youtube'),('{USER_A}','{TRACK_ACQUIRED}','other'),('{USER_B}','{TRACK_B}','youtube');\
         INSERT INTO music_likes(user_id,track_id) VALUES \
         ('{USER_A}','{TRACK_A}'),('{USER_A}','{TRACK_ACQUIRED}'),('{USER_B}','{TRACK_B}');\
         INSERT INTO playlists(id,user_id,title,artwork_url) VALUES \
         ('{IMPORT_A}','{USER_A}','Imported A','https://example.invalid/a.png'),\
         ('{IMPORT_B}','{USER_B}','Imported B',NULL);\
         INSERT INTO playlist_tracks(playlist_id,track_id,position) VALUES \
         ('{IMPORT_A}','{TRACK_B}',0),('{IMPORT_A}','{TRACK_A}',1),('{IMPORT_B}','{TRACK_ACQUIRED}',0);\
         INSERT INTO music_collections(id,owner_id,title,rules) VALUES \
         ('{FIXED}','{USER_A}','Collaborative',NULL),\
         ('{SMART}','{USER_A}','Smart','{{\"order\":\"artist\",\"limit\":5}}'::jsonb);\
         INSERT INTO music_members(collection_id,user_id,accepted) VALUES \
         ('{FIXED}','{USER_B}',true),('{FIXED}','{USER_C}',false);\
         INSERT INTO music_entries(id,collection_id,track_id,position) VALUES \
         ('40000000-0000-4000-8000-000000000001','{FIXED}','{TRACK_A}',0),\
         ('40000000-0000-4000-8000-000000000002','{FIXED}','{TRACK_A}',1),\
         ('40000000-0000-4000-8000-000000000003','{FIXED}','{TRACK_ACQUIRED}',2)"
    ))
    .execute(pool)
    .await?;
    Ok(())
}

fn path(params: &[(&str, &str)]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.extend_pairs(params);
    format!("/api/player/catalog?{}", query.finish())
}

async fn request(
    app: &Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
) -> Result<(StatusCode, HeaderMap, Value)> {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = app.clone().oneshot(builder.body(Body::empty())?).await?;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 2_000_000).await?;
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)?
    };
    Ok((status, headers, body))
}

async fn page(
    app: &Router,
    uri: &str,
    headers: &[(&str, &str)],
    schema_pages: &mut Vec<Value>,
) -> Result<Value> {
    let (status, response_headers, body) = request(app, Method::GET, uri, headers).await?;
    ensure!(status == StatusCode::OK, "{uri}: {status}, {body}");
    ensure!(response_headers[header::CACHE_CONTROL] == "private, no-store");
    schema_pages.push(body.clone());
    Ok(body)
}

fn check_typescript_schema(pages: &[Value]) -> Result<()> {
    let node =
        std::env::var("MINT_CATALOG_TEST_NODE").context("MINT_CATALOG_TEST_NODE is required")?;
    let mut child = Command::new(node)
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args([
            "--import",
            "tsx",
            "--input-type=module",
            "-e",
            r#"import { catalogPageSchema } from "./packages/client/src/playback.ts";
               let input = ""; process.stdin.setEncoding("utf8");
               for await (const chunk of process.stdin) input += chunk;
               for (const [index, page] of JSON.parse(input).entries()) {
                 const result = catalogPageSchema.safeParse(page);
                 if (!result.success) throw new Error(`page ${index}: ${JSON.stringify(result.error.issues)}`);
               }
               if (catalogPageSchema.safeParse({items:[],total:-1,start:0}).success)
                 throw new Error("schema negative control failed");"#,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .context("missing schema test stdin")?
        .write_all(&serde_json::to_vec(pages)?)?;
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "TypeScript catalogPageSchema rejected a real response: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

async fn wait_for_track_lock(pool: &PgPool) -> Result<()> {
    timeout(Duration::from_secs(4), async {
        loop {
            let blocked: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() \
                 AND wait_event_type='Lock' AND query ILIKE '%tracks%' AND pid<>pg_backend_pid())",
            )
            .fetch_one(pool)
            .await?;
            if blocked {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("catalog request did not block on tracks")??;
    Ok(())
}

async fn exercise(pool: &PgPool) -> Result<()> {
    let native_token = format!("mn1.{DEVICE}.{}", "a".repeat(43));
    seed(pool, &native_token).await?;
    let app = router(fixture_state(pool.clone(), true));
    let no_acquired = router(fixture_state(pool.clone(), false));
    let a = [("cookie", "mint_session=browser-a")];
    let b = [("cookie", "mint_session=browser-b")];
    let c = [("cookie", "mint_session=browser-c")];
    let bearer = format!("Bearer {native_token}");
    let native_cookie = format!("mint_session={native_token}");
    let mut schema_pages = Vec::new();

    for headers in [
        vec![],
        vec![("cookie", "mint_session=invalid")],
        vec![("cookie", "mint_session=browser-expired")],
        vec![("cookie", "mint_session=browser-disabled")],
        vec![("cookie", "mint_session=browser-a; mint_session=browser-b")],
        vec![("authorization", bearer.as_str())],
        vec![("cookie", native_cookie.as_str())],
    ] {
        let (status, h, _) = request(&app, Method::GET, "/api/player/catalog", &headers).await?;
        ensure!(
            status == StatusCode::UNAUTHORIZED,
            "unauthenticated browser route returned {status}"
        );
        ensure!(h[header::CACHE_CONTROL] == "private, no-store");
    }
    let (post, post_headers, _) = request(&app, Method::POST, "/api/player/catalog", &a).await?;
    ensure!(
        post == StatusCode::METHOD_NOT_ALLOWED
            && post_headers[header::CACHE_CONTROL] == "private, no-store"
    );
    let browser_evil = [
        ("cookie", "mint_session=browser-a"),
        ("origin", "https://evil.example"),
    ];
    let (status, h, _) = request(&app, Method::GET, "/api/player/catalog", &browser_evil).await?;
    ensure!(status == StatusCode::OK && !h.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
    let all = page(
        &app,
        "/api/player/catalog?sort=title&size=500",
        &a,
        &mut schema_pages,
    )
    .await?;
    ensure!(all["total"] == 4 && all["items"].as_array().context("items")?.len() == 4);
    let unconfigured = page(&no_acquired, "/api/player/catalog", &a, &mut schema_pages).await?;
    ensure!(unconfigured["total"] == 3 && !unconfigured.to_string().contains(TRACK_ACQUIRED));
    let other_user = page(
        &app,
        "/api/player/catalog?sort=title&size=500",
        &b,
        &mut schema_pages,
    )
    .await?;
    ensure!(
        other_user == all,
        "shared library must not depend on member"
    );
    let acquired_item = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == TRACK_ACQUIRED)
        .context("missing acquired track")?;
    ensure!(acquired_item.get("thumb").is_none() && acquired_item["duration"] == 22000);
    let p0 = page(
        &app,
        "/api/player/catalog?sort=title&size=1&start=0",
        &a,
        &mut schema_pages,
    )
    .await?;
    let p1 = page(
        &app,
        "/api/player/catalog?sort=title&size=1&start=1",
        &a,
        &mut schema_pages,
    )
    .await?;
    let tail = page(
        &app,
        "/api/player/catalog?size=1&start=1000000",
        &a,
        &mut schema_pages,
    )
    .await?;
    ensure!(
        p0["total"] == 4
            && p1["total"] == 4
            && p1["start"] == 1
            && p0["items"][0]["id"] != p1["items"][0]["id"]
    );
    ensure!(tail["total"] == 4 && tail["items"] == json!([]));

    let filters = [
        ("q", "CAFÉ"),
        ("artist", "%_\\"),
        ("album", "First"),
        ("codec", "flac"),
        ("minYear", "2020"),
        ("maxYear", "2021"),
        ("genre", "dream pop"),
        ("mood", "chill"),
        ("minBpm", "119"),
        ("maxBpm", "121"),
        ("camelotKey", "8a"),
        ("vocalType", "vocal"),
    ];
    let filtered_path = path(&filters);
    let filtered = page(&app, &filtered_path, &a, &mut schema_pages).await?;
    ensure!(
        filtered["total"] == 2
            && filtered["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["id"] == TRACK_A)
            && filtered["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["id"] == TRACK_B)
    );
    for item_type in ["artist", "album"] {
        for sort in ["artist", "title", "album", "newest"] {
            let result = page(
                &app,
                &path(&[("type", item_type), ("sort", sort)]),
                &a,
                &mut schema_pages,
            )
            .await?;
            ensure!(result["total"] == 2);
            ensure!(result["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["type"] == item_type));
        }
    }
    let artist = artist_id(ARTIST);
    let album = album_id(ARTIST, "First");
    let artist_page = page(
        &app,
        &path(&[("kind", "artist"), ("id", &artist), ("type", "album")]),
        &a,
        &mut schema_pages,
    )
    .await?;
    ensure!(
        artist_page["total"] == 1
            && artist_page["title"] == ARTIST
            && artist_page["items"][0]["id"] == album
    );
    ensure!(artist_page["artistProfile"]["status"] == "ready");
    ensure!(
        artist_page["artistProfile"]["profile"]["biography"].is_null()
            && artist_page["artistProfile"]["profile"]["listenCount"].is_null()
            && artist_page["artistProfile"]["profile"]["relatedArtists"]
                .as_array()
                .unwrap()
                .len()
                == 1
            && !artist_page.to_string().contains("historical private")
    );
    let album_page = page(
        &app,
        &path(&[("kind", "album"), ("id", &album)]),
        &a,
        &mut schema_pages,
    )
    .await?;
    ensure!(album_page["total"] == 2 && album_page["title"] == "First");
    for (kind, id) in [("artist", &artist), ("album", &album)] {
        let scoped = page(
            &app,
            &path(&[("kind", kind), ("id", id), ("q", "Beta")]),
            &a,
            &mut schema_pages,
        )
        .await?;
        ensure!(
            scoped["total"] == 1 && scoped["items"][0]["id"] == TRACK_B,
            "scoped search was ignored"
        );
    }

    let liked_a = page(
        &app,
        "/api/player/catalog?kind=liked",
        &a,
        &mut schema_pages,
    )
    .await?;
    let liked_b = page(
        &app,
        "/api/player/catalog?kind=liked",
        &b,
        &mut schema_pages,
    )
    .await?;
    ensure!(liked_a["total"] == 1 && liked_a["items"][0]["id"] == TRACK_A);
    ensure!(liked_b["total"] == 1 && liked_b["items"][0]["id"] == TRACK_B);
    let native_likes = page(
        &app,
        "/api/player/catalog?kind=native-liked",
        &a,
        &mut schema_pages,
    )
    .await?;
    ensure!(native_likes["total"] == 2);
    let one_like = page(
        &app,
        &path(&[("kind", "native-liked"), ("id", TRACK_ACQUIRED)]),
        &a,
        &mut schema_pages,
    )
    .await?;
    let other_like = page(
        &app,
        &path(&[("kind", "native-liked"), ("id", TRACK_ACQUIRED)]),
        &b,
        &mut schema_pages,
    )
    .await?;
    ensure!(
        one_like["total"] == 1
            && one_like["items"][0]["id"] == TRACK_ACQUIRED
            && other_like["total"] == 0
    );
    let liked_album = page(
        &app,
        "/api/player/catalog?kind=native-liked&type=album",
        &a,
        &mut schema_pages,
    )
    .await?;
    ensure!(liked_album["total"] == 2);

    let list_a = page(
        &app,
        "/api/player/catalog?type=playlist",
        &a,
        &mut schema_pages,
    )
    .await?;
    let list_b = page(
        &app,
        "/api/player/catalog?type=playlist",
        &b,
        &mut schema_pages,
    )
    .await?;
    ensure!(list_a["total"] == 1 && list_a["items"][0]["id"] == IMPORT_A);
    ensure!(list_b["total"] == 1 && list_b["items"][0]["id"] == IMPORT_B);
    let imported = page(
        &app,
        &path(&[("kind", "playlist"), ("id", IMPORT_A)]),
        &a,
        &mut schema_pages,
    )
    .await?;
    ensure!(
        imported["total"] == 2
            && imported["title"] == "Imported A"
            && imported["items"][0]["id"] == TRACK_B
            && imported["items"][1]["id"] == TRACK_A
    );
    ensure!(
        request(
            &app,
            Method::GET,
            &path(&[("kind", "playlist"), ("id", IMPORT_A)]),
            &b
        )
        .await?
        .0 == StatusCode::NOT_FOUND
    );
    let fixed_a = page(
        &app,
        &path(&[("kind", "playlist"), ("id", FIXED), ("size", "2")]),
        &a,
        &mut schema_pages,
    )
    .await?;
    let fixed_b = page(
        &app,
        &path(&[
            ("kind", "playlist"),
            ("id", FIXED),
            ("size", "2"),
            ("start", "2"),
        ]),
        &b,
        &mut schema_pages,
    )
    .await?;
    ensure!(
        fixed_a["total"] == 3
            && fixed_a["items"][0]["id"] == TRACK_A
            && fixed_a["items"][1]["id"] == TRACK_A
    );
    ensure!(fixed_a["items"][0]["occurrenceId"] != fixed_a["items"][1]["occurrenceId"]);
    ensure!(fixed_b["start"] == 2 && fixed_b["items"][0]["id"] == TRACK_ACQUIRED);
    ensure!(
        request(
            &app,
            Method::GET,
            &path(&[("kind", "playlist"), ("id", FIXED)]),
            &c
        )
        .await?
        .0 == StatusCode::NOT_FOUND
    );
    ensure!(
        request(
            &app,
            Method::GET,
            &path(&[("kind", "playlist"), ("id", SMART)]),
            &a
        )
        .await?
        .0 == StatusCode::BAD_REQUEST
    );
    let playlist_albums = page(
        &app,
        &path(&[("kind", "playlist"), ("id", FIXED), ("type", "album")]),
        &a,
        &mut schema_pages,
    )
    .await?;
    ensure!(playlist_albums["total"] == 2);

    let long_q = "🎵".repeat(51);
    let malformed = vec![
        "/api/player/catalog?kind=spotify".to_owned(),
        "/api/player/catalog?kind=playlist".to_owned(),
        "/api/player/catalog?kind=playlist&id=bad".to_owned(),
        "/api/player/catalog?kind=native-liked&id=bad".to_owned(),
        "/api/player/catalog?type=video".to_owned(),
        "/api/player/catalog?sort=unknown".to_owned(),
        "/api/player/catalog?start=-1".to_owned(),
        "/api/player/catalog?start=1000001".to_owned(),
        "/api/player/catalog?start=0.5".to_owned(),
        "/api/player/catalog?size=0".to_owned(),
        "/api/player/catalog?size=2001".to_owned(),
        "/api/player/catalog?minYear=2021&maxYear=2020".to_owned(),
        "/api/player/catalog?minBpm=150&maxBpm=100".to_owned(),
        "/api/player/catalog?maxBpm=NaN".to_owned(),
        "/api/player/catalog?unknown=1".to_owned(),
        "/api/player/catalog?type=track&type=artist".to_owned(),
        "/api/player/catalog?q=%GG".to_owned(),
        "/api/player/catalog?q=%FF".to_owned(),
        "/api/player/catalog?q=%00".to_owned(),
        path(&[("q", &long_q)]),
        path(&[("kind", "artist"), ("id", "ar_YQ=")]),
        path(&[("kind", "artist"), ("id", &artist), ("genre", "rock")]),
    ];
    for uri in malformed {
        let (status, h, _) = request(&app, Method::GET, &uri, &a).await?;
        ensure!(
            status == StatusCode::BAD_REQUEST,
            "{uri} unexpectedly returned {status}"
        );
        ensure!(h[header::CACHE_CONTROL] == "private, no-store");
    }
    sqlx::query("UPDATE tracks SET title=repeat('x',1001) WHERE id=$1")
        .bind(Uuid::parse_str(TRACK_A)?)
        .execute(pool)
        .await?;
    ensure!(
        request(&app, Method::GET, "/api/player/catalog", &a)
            .await?
            .0
            == StatusCode::SERVICE_UNAVAILABLE
    );
    sqlx::query("UPDATE tracks SET title='Café Alpha' WHERE id=$1")
        .bind(Uuid::parse_str(TRACK_A)?)
        .execute(pool)
        .await?;
    check_typescript_schema(&schema_pages)?;

    let mut lock = pool.begin().await?;
    sqlx::query("LOCK TABLE tracks IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await?;
    let revoke_app = app.clone();
    let pending = tokio::spawn(async move {
        request(
            &revoke_app,
            Method::GET,
            "/api/player/catalog",
            &[("cookie", "mint_session=browser-revoke")],
        )
        .await
    });
    wait_for_track_lock(pool).await?;
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(hash("browser-revoke"))
        .execute(pool)
        .await?;
    lock.rollback().await?;
    ensure!(
        pending.await??.0 == StatusCode::UNAUTHORIZED,
        "revoked browser read returned data"
    );

    let mut lock = pool.begin().await?;
    sqlx::query("LOCK TABLE tracks IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await?;
    let member_app = app.clone();
    let fixed_path = path(&[("kind", "playlist"), ("id", FIXED)]);
    let pending = tokio::spawn(async move {
        request(
            &member_app,
            Method::GET,
            &fixed_path,
            &[("cookie", "mint_session=browser-b")],
        )
        .await
    });
    wait_for_track_lock(pool).await?;
    sqlx::query("UPDATE music_members SET accepted=false WHERE collection_id=$1 AND user_id=$2")
        .bind(Uuid::parse_str(FIXED)?)
        .bind(Uuid::parse_str(USER_B)?)
        .execute(pool)
        .await?;
    lock.rollback().await?;
    ensure!(
        pending.await??.0 == StatusCode::NOT_FOUND,
        "revoked playlist membership returned data"
    );

    let mut lock = pool.begin().await?;
    sqlx::query("LOCK TABLE tracks IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await?;
    let read_app = app.clone();
    let pending = tokio::spawn(async move {
        request(
            &read_app,
            Method::GET,
            "/api/player/catalog",
            &[("cookie", "mint_session=browser-a")],
        )
        .await
    });
    wait_for_track_lock(pool).await?;
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(hash("browser-a"))
        .execute(pool)
        .await?;
    lock.rollback().await?;
    ensure!(
        pending.await??.0 == StatusCode::UNAUTHORIZED,
        "revoked browser read returned data"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires session PostgreSQL password file, Linux Node/tsx, and CREATE DATABASE privileges"]
async fn browser_catalog_real_router_contract() -> Result<()> {
    let password_file = std::env::var("MINT_CATALOG_TEST_PG_PASSWORD_FILE")
        .context("MINT_CATALOG_TEST_PG_PASSWORD_FILE is required")?;
    let password = std::fs::read_to_string(password_file)?;
    let options = PgConnectOptions::new()
        .host("127.0.0.1")
        .port(55439)
        .username("ubuntu")
        .password(password.trim_end_matches(['\r', '\n']))
        .database("postgres")
        .disable_statement_logging();
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_browser_catalog_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result = AssertUnwindSafe(async {
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .connect_with(options.database(&db))
            .await?;
        let result = async {
            migrate(&pool).await?;
            exercise(&pool).await
        }
        .await;
        pool.close().await;
        result
    })
    .catch_unwind()
    .await;
    let cleanup = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await;
    admin.close().await;
    cleanup.context("failed to drop isolated catalog test database")?;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
