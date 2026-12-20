use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn port() -> Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port())
}
async fn ready(port: u16) -> Result<()> {
    timeout(Duration::from_secs(15), async {
        while TcpStream::connect(("127.0.0.1", port)).await.is_err() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .context("process did not start")
}
async fn get(port: u16, path: &str, ip: &str) -> Result<(u16, String, serde_json::Value)> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    socket
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: {ip}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await?;
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(10), socket.read_to_end(&mut bytes)).await??;
    let split = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("bad HTTP")?;
    let headers = String::from_utf8(bytes[..split].to_vec())?;
    let status = headers
        .split_whitespace()
        .nth(1)
        .context("missing status")?
        .parse()?;
    Ok((
        status,
        headers,
        serde_json::from_slice(&bytes[split + 4..])?,
    ))
}
fn database_url(input: &str) -> Result<url::Url> {
    let url = url::Url::parse(input)?;
    let rest = input.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    let (authority, path) = rest.split_once('/').unwrap_or(("", ""));
    let authority = authority.rsplit('@').next().unwrap_or("");
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && host == "127.0.0.1"
            && (port.is_empty() || port.bytes().all(|b| b.is_ascii_digit()))
            && url.host_str() == Some("127.0.0.1")
            && path == "mint_library_test"
            && url.path() == "/mint_library_test"
            && url.query().is_none()
            && url.fragment().is_none(),
        "test database URL must target 127.0.0.1/mint_library_test"
    );
    Ok(url)
}
async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires explicit disposable local PostgreSQL, private Redis and media binaries, and trusted library route registration"]
async fn browser_library_process_contract() -> Result<()> {
    let mut url = database_url(&std::env::var("API_TEST_DATABASE_URL")?)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_browser_library_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        url.set_path(&db);
        let pool = PgPoolOptions::new().max_connections(4).connect(url.as_str()).await?;
        migrate(&pool).await?;
        sqlx::raw_sql("INSERT INTO tracks(title,artist,album,stage,detail,file_path,youtube_video_id)
          SELECT 'same','Artist','Album','ready','public-detail','/private/secret', 'vid-' || n FROM generate_series(1,55) n;
          INSERT INTO tracks(title,artist,album,stage,file_path) VALUES
          ('Moonlight','Beyonce','Café Blue Sky','analyzing','/private/search'),
          ('Invisible','Someone','Album','queued','/private/queued');")
            .execute(&pool).await?;
        let fixture = Fixture(std::env::current_dir()?.join(format!("browser-library-fixture-{}-{nonce}", std::process::id())));
        std::fs::create_dir(&fixture.0)?;
        let rp = port()?; let mp = port()?; let ap = port()?;
        let _redis = Process(Command::new(std::env::var("API_TEST_REDIS_SERVER")?).env_clear()
            .args(["--bind","127.0.0.1","--port",&rp.to_string(),"--save","","--appendonly","no"])
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let _media = Process(Command::new(std::env::var("API_TEST_MEDIA")?).env_clear()
            .env("MUSIC_DIR",&fixture.0).env("MEDIA_GRPC_LISTEN",format!("127.0.0.1:{mp}"))
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(rp).await?; ready(mp).await?;
        let _api = Process(Command::new(env!("CARGO_BIN_EXE_mint-native-api"))
            .env_clear().env("MINT_API_PUBLIC_LIBRARY","true").env("MINT_API_TRUST_PROXY","true")
            .env("DATABASE_URL",url.as_str()).env("REDIS_URL",format!("redis://127.0.0.1:{rp}/"))
            .env("MEDIA_GRPC_URL",format!("http://127.0.0.1:{mp}")).env("EXISTING_MUSIC_DIR",&fixture.0)
            .env("PUBLIC_URL","https://allowed.example").env("LISTEN",format!("127.0.0.1:{ap}"))
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(ap).await?;
        let ambiguous = get(ap,"/api/library","192.0.2.1, 198.51.100.1").await?;
        ensure!(ambiguous.0 == 400 && ambiguous.2["error"] == "bad_request");
        let first = get(ap,"/api/library","192.0.2.1").await?;
        ensure!(first.0 == 200);
        let tracks = first.2["tracks"].as_array().context("missing tracks")?;
        ensure!(tracks.len() == 50 && !first.2.to_string().contains("/private/"));
        ensure!(tracks[0]["artist"] == "Artist" && tracks[0]["detail"] == "public-detail");
        let cursor = first.2["nextCursor"].as_str().context("missing cursor")?;
        let second = get(ap,&format!("/api/library?cursor={cursor}"),"192.0.2.1").await?;
        ensure!(second.0 == 200 && second.2["tracks"].as_array().context("missing second page")?.len() == 6);
        let mut ids = std::collections::HashSet::new();
        let mut previous = None;
        for track in tracks.iter().chain(second.2["tracks"].as_array().unwrap()) {
            let id = track["id"].as_str().context("missing id")?;
            ensure!(ids.insert(id));
            let key = (track["artist"].as_str().context("missing artist")?.to_lowercase(),
                track["title"].as_str().context("missing title")?.to_lowercase(), id);
            if let Some(ref prev) = previous { ensure!(prev < &key); }
            previous = Some(key);
            ensure!(track.get("filePath").is_none() && track.get("error").is_none());
        }
        ensure!(second.2["nextCursor"].is_null());
        let found = get(ap,"/api/library?q=moonl%20blue","192.0.2.1").await?;
        ensure!(found.0 == 200 && found.2["tracks"].as_array().unwrap().len() == 1);
        let fuzzy = get(ap,"/api/library?q=moonligt","192.0.2.1").await?;
        ensure!(fuzzy.0 == 200 && fuzzy.2["tracks"].as_array().unwrap().iter().any(|t| t["title"] == "Moonlight"));
        let bad = URL_SAFE_NO_PAD.encode(br#"["a","b","not-a-uuid"]"#);
        let bad_response = get(ap,&format!("/api/library?cursor={bad}"),"192.0.2.1").await?;
        ensure!(bad_response.0 == 400 && bad_response.2["error"] == "bad_request");
        let accented = get(ap,"/api/library?q=caf%C3%A9","192.0.2.1").await?;
        ensure!(accented.0 == 200 && accented.2["tracks"].as_array().unwrap().len() == 1);
        let cursor_fields: Vec<String> = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(cursor)?)?;
        let boundary = uuid::Uuid::parse_str(&cursor_fields[2])?;
        sqlx::query("UPDATE tracks SET artist='Zzz' WHERE id=$1").bind(boundary).execute(&pool).await?;
        for deleted in [false,true] {
            if deleted { sqlx::query("DELETE FROM tracks WHERE id=$1").bind(boundary).execute(&pool).await?; }
            let expected: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM tracks WHERE stage IN ('ready','analyzing') AND (lower(artist),lower(title),id)>($1,$2,$3) ORDER BY lower(artist),lower(title),id LIMIT 50")
                .bind(&cursor_fields[0]).bind(&cursor_fields[1]).bind(boundary).fetch_all(&pool).await?;
            let page = get(ap,&format!("/api/library?cursor={cursor}"),"192.0.2.1").await?;
            ensure!(page.0 == 200, "cursor failed after prior row change or deletion");
            let actual: Vec<uuid::Uuid> = page.2["tracks"].as_array().context("missing page")?.iter()
                .map(|t| uuid::Uuid::parse_str(t["id"].as_str().unwrap())).collect::<Result<_,_>>()?;
            ensure!(actual == expected, "page differs from direct keyset predicate");
        }
        let arbitrary = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&["other", &cursor_fields[1], &cursor_fields[2]])?);
        ensure!(get(ap,&format!("/api/library?cursor={arbitrary}"),"192.0.2.1").await?.0 == 200);
        sqlx::raw_sql("INSERT INTO tracks(title,artist,stage,file_path)
          SELECT 'boundary','İ','ready','/private/key' FROM generate_series(1,51)").execute(&pool).await?;
        let unicode_page = get(ap,"/api/library?q=boundary","192.0.2.4").await?;
        ensure!(unicode_page.0 == 200);
        let c = unicode_page.2["nextCursor"].as_str().context("missing Unicode cursor")?;
        let parts: Vec<String> = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(c)?)?;
        let db_lower: (String, String) = sqlx::query_as("SELECT lower('İ'), lower('boundary')").fetch_one(&pool).await?;
        ensure!((parts[0].clone(), parts[1].clone()) == db_lower, "cursor must use PostgreSQL casing");
        let id = uuid::Uuid::parse_str(&parts[2])?;
        let expected: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM tracks WHERE title='boundary' AND (lower(artist),lower(title),id)>($1,$2,$3) ORDER BY lower(artist),lower(title),id LIMIT 50")
            .bind(&parts[0]).bind(&parts[1]).bind(id).fetch_all(&pool).await?;
        let last = get(ap,&format!("/api/library?q=boundary&cursor={c}"),"192.0.2.4").await?;
        ensure!(last.0 == 200);
        let actual: Vec<uuid::Uuid> = last.2["tracks"].as_array().context("missing Unicode page")?.iter()
            .map(|t| uuid::Uuid::parse_str(t["id"].as_str().unwrap())).collect::<Result<_,_>>()?;
        ensure!(actual == expected, "Unicode cursor must follow PostgreSQL tuple semantics");
        let first_ids: std::collections::HashSet<&str> = unicode_page.2["tracks"].as_array().context("missing Unicode first page")?
            .iter().filter_map(|t| t["id"].as_str()).collect();
        let last_ids: Vec<&str> = last.2["tracks"].as_array().unwrap().iter().filter_map(|t| t["id"].as_str()).collect();
        ensure!(first_ids.len() == 50 && last_ids.len() == 1 && last_ids.iter().all(|id| !first_ids.contains(id)),
            "Unicode cursor must neither repeat nor skip rows");
        for _ in 0..120 { ensure!(get(ap,"/api/library","192.0.2.2").await?.0 == 200); }
        let limited = get(ap,"/api/library","192.0.2.2").await?;
        ensure!(limited.0 == 429 && limited.1.to_ascii_lowercase().contains("retry-after: 60"));
        let untrusted_port = port()?;
        let _untrusted = Process(Command::new(env!("CARGO_BIN_EXE_mint-native-api"))
            .env_clear().env("MINT_API_PUBLIC_LIBRARY","true")
            .env("DATABASE_URL",url.as_str()).env("REDIS_URL",format!("redis://127.0.0.1:{rp}/"))
            .env("MEDIA_GRPC_URL",format!("http://127.0.0.1:{mp}")).env("EXISTING_MUSIC_DIR",&fixture.0)
            .env("PUBLIC_URL","https://allowed.example").env("LISTEN",format!("127.0.0.1:{untrusted_port}"))
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(untrusted_port).await?;
        for i in 0..120 {
            ensure!(get(untrusted_port,"/api/library",&format!("198.51.100.{i}")).await?.0 == 200);
        }
        ensure!(get(untrusted_port,"/api/library","203.0.113.1").await?.0 == 429);
        sqlx::query("UPDATE tracks SET detail=repeat('x',4097) WHERE title='same'").execute(&pool).await?;
        let oversized = get(ap,"/api/library","192.0.2.3").await?;
        ensure!(oversized.0 == 503 && oversized.2["error"] == "resource_limit");
        pool.close().await;
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    result
}
