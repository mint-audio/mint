#![cfg(unix)]

use std::{
    io::{BufRead, BufReader, Read},
    net::SocketAddr,
    process::{Child, Command, Stdio},
    str::FromStr,
    time::Duration,
};

use reqwest::{Client, StatusCode, Url};
use serde_json::{json, Value};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

const BASELINE: &str = include_str!("../migrations/0000_init.sql");

const ARTIST: &str = "11111111-1111-4111-8111-111111111111";
const ALBUM: &str = "22222222-2222-4222-8222-222222222222";
const TOKEN: &str = "synthetic-bridge-token-for-executable-test";
const LIMIT: usize = 1_000_000;

struct OwnedChild(Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None) | Err(_)) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

async fn request(builder: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let mut response = builder.send().await.expect("loopback request");
    let status = response.status();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.expect("response chunk") {
        assert!(bytes.len() + chunk.len() <= LIMIT, "response too large");
        bytes.extend_from_slice(&chunk);
    }
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

async fn request_h2c(address: SocketAddr, body: &Value) -> (StatusCode, Value) {
    let socket = tokio::net::TcpStream::connect(address).await.unwrap();
    let (mut client, connection) = h2::client::handshake(socket).await.unwrap();
    let task = tokio::spawn(connection);
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("http://{address}/v1/albums/hydrate"))
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("content-type", "application/json")
        .body(())
        .unwrap();
    let (response, mut stream) = client.send_request(request, false).unwrap();
    stream
        .send_data(bytes::Bytes::from(serde_json::to_vec(body).unwrap()), true)
        .unwrap();
    let response = response.await.unwrap();
    assert_eq!(response.version(), http::Version::HTTP_2);
    let status = response.status();
    let mut body = response.into_body();
    let mut bytes = Vec::new();
    while let Some(chunk) = body.data().await {
        let chunk = chunk.unwrap();
        assert!(bytes.len() + chunk.len() <= LIMIT);
        bytes.extend_from_slice(&chunk);
    }
    task.abort();
    let _ = task.await;
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn start_catalog(
    url: &str,
    schema: &str,
) -> (OwnedChild, SocketAddr, std::thread::JoinHandle<()>) {
    let mut child_url = Url::parse(url).unwrap();
    child_url
        .query_pairs_mut()
        .append_pair("options[search_path]", schema);
    let mut command = Command::new(env!("CARGO_BIN_EXE_mint-catalog-rs"));
    command
        .env_clear()
        .env("DATABASE_URL", child_url.as_str())
        .env("CATALOG_RS_LISTEN", "127.0.0.1:0")
        .env("CATALOG_BRIDGE_TOKEN", TOKEN)
        .env("CATALOG_DEMAND_TOKEN", TOKEN)
        .env("CATALOG_MUSICBRAINZ_ARTIST_WORKER", "false")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = OwnedChild(command.spawn().expect("start owned catalog executable"));
    let stderr = child.0.stderr.take().unwrap();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let reader = std::thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut line = Vec::new();
        let result = reader.by_ref().take(4096).read_until(b'\n', &mut line);
        let _ = sender.send(result.map(|_| line));
        let mut sink = [0; 1024];
        while let Ok(n) = reader.read(&mut sink) {
            if n == 0 {
                break;
            }
        }
    });
    let line = tokio::time::timeout(Duration::from_secs(10), receiver)
        .await
        .expect("startup timed out")
        .expect("stderr reader stopped")
        .expect("startup output");
    let line = std::str::from_utf8(&line).unwrap().trim();
    let address: SocketAddr = line
        .strip_prefix("mint-catalog-rs listening on ")
        .expect("bound address log")
        .parse()
        .expect("valid bound address");
    assert_eq!(address.ip().to_string(), "127.0.0.1");
    assert_ne!(address.port(), 0);
    (child, address, reader)
}

async fn stop_catalog(mut child: OwnedChild, reader: std::thread::JoinHandle<()>) {
    assert!(child.0.try_wait().unwrap().is_none(), "child exited early");
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    assert_eq!(unsafe { kill(child.0.id() as i32, 15) }, 0, "SIGTERM");
    let status = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SIGTERM shutdown timed out");
    assert!(status.success(), "catalog did not exit cleanly: {status}");
    reader.join().unwrap();
}

async fn exercise(url: String, schema: String) {
    let options = PgConnectOptions::from_str(&url).unwrap();
    let fixture = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(3))
        .connect_with(options.options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    sqlx::raw_sql(BASELINE).execute(&fixture).await.unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO entities
          (key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
        VALUES
          ('musicbrainz:global:artist:11111111-1111-4111-8111-111111111111',
           'musicbrainz','musicbrainz',1,'global','artist','11111111-1111-4111-8111-111111111111',
           'Fixture Artist','Fixture Artist','',ARRAY[]::text[],
           'https://musicbrainz.org/artist/11111111-1111-4111-8111-111111111111','Fixture Artist'),
          ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222',
           'musicbrainz','musicbrainz',1,'global','album','22222222-2222-4222-8222-222222222222',
           'Fixture Album','Fixture Artist','',ARRAY[]::text[],
           'https://musicbrainz.org/release-group/22222222-2222-4222-8222-222222222222','Fixture Album');
        INSERT INTO edges(source,target,relation) VALUES
          ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222',
           'musicbrainz:global:artist:11111111-1111-4111-8111-111111111111','artist');
        "#,
    )
    .execute(&fixture)
    .await
    .unwrap();

    let (child, address, reader) = start_catalog(&url, &schema).await;
    let base = format!("http://{address}");
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();

    let (status, health) = request(client.get(format!("{base}/healthz"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health["status"], "ok");
    let (status, ready) = request(client.get(format!("{base}/readyz"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ready["database_search"], "ready");
    let (status, search) = request(client.get(format!(
        "{base}/v1/search?q=fixture&kind=album&source=musicbrainz&mode=lexical"
    )))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(search["results"].as_array().unwrap().len(), 1);
    assert_eq!(search["results"][0]["title"], "Fixture Album");
    assert_eq!(search["mode"], "lexical");
    assert_eq!(search["degraded"], false);
    for mode in ["", "&mode=hybrid"] {
        let (status, result) = request(client.get(format!(
            "{base}/v1/search?q=fixture&kind=album&source=musicbrainz{mode}"
        )))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["mode"], "lexical");
        assert_eq!(result["degraded"], true);
    }
    let (status, unsupported) = request(client.get(format!(
        "{base}/v1/search?q=fixture&source=not-allowlisted&mode=lexical"
    )))
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(unsupported["code"], "provider_unavailable");

    let bridge = format!("{base}/v1/artists/{ARTIST}/albums");
    assert_eq!(
        request(client.get(&bridge)).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        request(client.get(&bridge).bearer_auth("invalid")).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, albums) = request(client.get(&bridge).bearer_auth(TOKEN)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(albums["items"][0]["id"], ALBUM);
    let priority = format!("{base}/v1/priority/artists");
    assert_eq!(
        client
            .post(&priority)
            .bearer_auth(TOKEN)
            .json(&json!({"add": [ARTIST]}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );

    stop_catalog(child, reader).await;

    let group = Uuid::parse_str(ALBUM).unwrap();
    let release = Uuid::new_v4();
    let generation = Uuid::new_v4();
    let medium = Uuid::new_v4();
    let track = Uuid::new_v4();
    let recording = Uuid::new_v4();
    let album_key = format!("musicbrainz:global:album:{group}");
    let job_key = format!("mb-release:{album_key}:{release}:0");
    sqlx::query(
        r#"INSERT INTO catalog_rs_mirror_generations
           (generation,release_group_id,release_id,album_revision,job_key,replication_sequence,
            media_count,track_count,snapshot_version)
           SELECT $1,$2,$3,revision,$4,42,1,1,2 FROM entities WHERE key=$5"#,
    )
    .bind(generation)
    .bind(group)
    .bind(release)
    .bind(job_key)
    .bind(&album_key)
    .execute(&fixture)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO catalog_rs_mirror_media(generation,position,medium_id,track_count) \
         VALUES ($1,1,$2,1)",
    )
    .bind(generation)
    .bind(medium)
    .execute(&fixture)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_rs_mirror_occurrences
           (generation,disc,position,track_id,recording_id,is_data_track,title,artist_credit,number,duration_ms)
           VALUES ($1,1,0,$2,$3,false,'Prelude','Artist & Guest','0',NULL)"#,
    )
    .bind(generation)
    .bind(track)
    .bind(recording)
    .execute(&fixture)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO catalog_rs_mirror_current(release_group_id,generation) VALUES ($1,$2)",
    )
    .bind(group)
    .bind(generation)
    .execute(&fixture)
    .await
    .unwrap();

    let (child, address, reader) = start_catalog(&url, &schema).await;
    let hydrate = format!("http://{address}/v1/albums/hydrate");
    let body = json!({"keys":[album_key],"limit":1});
    assert_eq!(
        request(client.post(&hydrate).json(&body)).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, page) = request(client.post(&hydrate).bearer_auth(TOKEN).json(&body)).await;
    assert_eq!(status, StatusCode::OK);
    let album = &page["albums"][0];
    assert_eq!(album["tracks"][0]["track_id"], track.to_string());
    assert_eq!(album["tracks"][0]["position"], 0);
    assert_eq!(
        album["tracks"][0]["track_artist_identity_status"],
        "missing"
    );
    let fingerprint = album["generation"].as_str().unwrap();
    let (h2_status, h2_page) = request_h2c(address, &body).await;
    assert_eq!(h2_status, StatusCode::OK);
    assert_eq!(h2_page["albums"][0]["generation"], fingerprint);
    assert_eq!(
        h2_page["albums"][0]["tracks"][0]["track_id"],
        track.to_string()
    );
    let replay = json!({"keys":[album_key],"generation":fingerprint,"offset":0,"limit":1});
    assert_eq!(
        request(client.post(&hydrate).bearer_auth(TOKEN).json(&replay))
            .await
            .0,
        StatusCode::OK
    );
    stop_catalog(child, reader).await;

    fixture.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn executable_serves_real_schema_and_shuts_down() {
    let url = std::env::var("MINT_CATALOG_RS_TEST_DATABASE_URL").expect("test database URL");
    let parsed = Url::parse(&url).expect("PostgreSQL URL");
    assert!(matches!(parsed.scheme(), "postgres" | "postgresql"));
    assert_eq!(parsed.host_str(), Some("127.0.0.1"));
    let path = parsed.path();
    assert!(
        path == "/mint_catalog_rs_test"
            || path
                .strip_prefix("/mint_catalog_rs_test_")
                .is_some_and(|suffix| suffix.len() == 32
                    && suffix
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
        "invalid disposable database name"
    );
    assert!(
        parsed.query_pairs().all(|(key, value)| key == "sslmode"
            && matches!(
                value.as_ref(),
                "disable" | "allow" | "prefer" | "require" | "verify-ca" | "verify-full"
            )),
        "test URL must not override connection options"
    );
    let options = PgConnectOptions::from_str(&url).expect("valid PostgreSQL URL");
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(3))
        .connect_with(options)
        .await
        .expect("connect to disposable test database");
    let schema = format!("mint_catalog_rs_exec_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .expect("create isolated schema");

    // A task boundary makes panics and timeouts observable before dropping the schema.
    let mut task = tokio::spawn(exercise(url, schema.clone()));
    let result = tokio::time::timeout(Duration::from_secs(60), &mut task).await;
    if result.is_err() {
        task.abort();
        let _ = task.await;
    }
    let cleanup = tokio::time::timeout(
        Duration::from_secs(10),
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE")).execute(&admin),
    )
    .await;
    admin.close().await;
    cleanup
        .expect("schema cleanup timed out")
        .expect("drop isolated schema");
    result.unwrap().expect("executable test failed");
}
