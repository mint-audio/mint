use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::{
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
struct Fixture(std::path::PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[tokio::test]
#[ignore = "requires disposable PostgreSQL and task-owned Redis and media binaries"]
async fn acquired_catalog_discovery_contract() -> Result<()> {
    let mut url = database_url(&std::env::var("API_TEST_DATABASE_URL")?)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_api_acquired_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        url.set_path(&db);
        let pool = PgPoolOptions::new().max_connections(4).connect(url.as_str()).await?;
        migrate(&pool).await?;
        let fixture = Fixture(std::env::current_dir()?.join(format!("test-acquired-{}-{nonce}", std::process::id())));
        std::fs::create_dir(&fixture.0)?;
        let indexed = fixture.0.join("indexed");
        let acquired = fixture.0.join("acquired");
        std::fs::create_dir(&indexed)?;
        std::fs::create_dir(&acquired)?;
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES ('00000000-0000-4000-8000-000000000001','user@example.invalid','User','x','active')").execute(&pool).await?;
        let token = "acquired-catalog-cookie";
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES ($1,'00000000-0000-4000-8000-000000000001',now()+interval '1 hour','browser')")
            .bind(hex::encode(Sha256::digest(token.as_bytes()))).execute(&pool).await?;
        sqlx::query("INSERT INTO tracks(title,artist,album,stage,existing_library_key,existing_file_path,file_path,detail,source,youtube_video_id) VALUES
            ('Indexed','Artist','Album','ready','mint-fs:indexed.mp3',$1,NULL,NULL,NULL,NULL),
            ('Acquired A','Artist','Album','ready','mint-fs:indexed3.mp3',$8,$2,'/private/provider','cobalt','provider-id'),
            ('Acquired B','Artist','Album','analyzing',NULL,$3,NULL,NULL,NULL,NULL),
            ('Invalid override','Artist','Album','ready','mint-fs:indexed2.mp3',$4,'/outside.mp3',NULL,NULL,NULL),
            ('Invalid traversal','Artist','Album','ready',NULL,NULL,$5,NULL,NULL,NULL),
            ('Invalid type','Artist','Album','ready',NULL,NULL,$6,NULL,NULL,NULL),
            ('Queued acquired','Artist','Album','queued',NULL,NULL,$7,NULL,NULL,NULL)")
            .bind(indexed.join("indexed.mp3").to_string_lossy().to_string())
            .bind(acquired.join("a.mp3").to_string_lossy().to_string())
            .bind(acquired.join("b.flac").to_string_lossy().to_string())
            .bind(indexed.join("indexed2.mp3").to_string_lossy().to_string())
            .bind(format!("{}/../escape.mp3", acquired.display()))
            .bind(acquired.join("bad.txt").to_string_lossy().to_string())
            .bind(acquired.join("queued.mp3").to_string_lossy().to_string())
            .bind(indexed.join("indexed3.mp3").to_string_lossy().to_string()).execute(&pool).await?;
        let rp = port()?; let mp = port()?; let ap = port()?; let disabled_ap = port()?;
        let _redis = Process(Command::new(std::env::var("API_TEST_REDIS_SERVER")?).args(["--bind","127.0.0.1","--port",&rp.to_string(),"--save","","--appendonly","no"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let _media = Process(Command::new(std::env::var("API_TEST_MEDIA")?).env("MUSIC_DIR",&indexed).env("MEDIA_ACQUIRED_DIR",&acquired).env("MEDIA_GRPC_LISTEN",format!("127.0.0.1:{mp}")).env_remove("MEDIA_MP3_CACHE_DIR").stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(rp).await?; ready(mp).await?;
        let start = |port: u16, enabled: bool| -> Result<Process> {
            let mut command = Command::new(env!("CARGO_BIN_EXE_mint-native-api"));
            command.env("DATABASE_URL",url.as_str()).env("REDIS_URL",format!("redis://127.0.0.1:{rp}/")).env("MEDIA_GRPC_URL",format!("http://127.0.0.1:{mp}")).env("EXISTING_MUSIC_DIR",&indexed).env("PUBLIC_URL","https://example.invalid").env("LISTEN",format!("127.0.0.1:{port}")).env_remove("MINT_API_BROWSER_AUDIO").stdout(Stdio::null()).stderr(Stdio::null());
            if enabled { command.env("MINT_API_ACQUIRED_DIR",&acquired); } else { command.env_remove("MINT_API_ACQUIRED_DIR"); }
            Ok(Process(command.spawn()?))
        };
        let _api = start(ap,true)?; let _disabled = start(disabled_ap,false)?;
        ready(ap).await?; ready(disabled_ap).await?;
        let auth = format!("Cookie: mint_session={token}\r\n");
        let catalog = "/api/player/catalog";
        ensure!(request(ap,"GET",catalog,"","").await?.0 == 401);
        ensure!(request(ap,"GET","/api/music/discover?mode=recent","","").await?.0 == 401);
        let page = request(ap,"GET",&format!("{catalog}?sort=title&size=1&start=1"),&auth,"").await?;
        let page: serde_json::Value = serde_json::from_slice(&page.2)?;
        ensure!(page["total"] == 3 && page["start"] == 1 && page["items"][0]["title"] == "Acquired B");
        let acquired_only = request(ap,"GET",&format!("{catalog}?q=Acquired&sort=title"),&auth,"").await?;
        let acquired_only: serde_json::Value = serde_json::from_slice(&acquired_only.2)?;
        ensure!(acquired_only["total"] == 2 && acquired_only["items"][0]["title"] == "Acquired A");
        let albums = request(ap,"GET",&format!("{catalog}?type=album"),&auth,"").await?;
        ensure!(serde_json::from_slice::<serde_json::Value>(&albums.2)?["total"] == 1);
        let disabled = request(disabled_ap,"GET",catalog,&auth,"").await?;
        ensure!(serde_json::from_slice::<serde_json::Value>(&disabled.2)?["total"] == 1);
        let recent = request(ap,"GET","/api/music/discover?mode=recent",&auth,"").await?;
        let recent: serde_json::Value = serde_json::from_slice(&recent.2)?;
        ensure!(recent["items"].as_array().context("missing discovery items")?.len() == 3);
        let json = recent.to_string();
        ensure!(!json.contains("/private/") && !json.contains("provider-id") && !json.contains(acquired.to_str().context("invalid acquired root")?));
        pool.close().await;
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    admin.close().await;
    result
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
async fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &str,
    body: &str,
) -> Result<(u16, String, Vec<u8>)> {
    request_timed(port, method, path, headers, body, Duration::from_secs(10)).await
}

async fn request_timed(
    port: u16,
    method: &str,
    path: &str,
    headers: &str,
    body: &str,
    deadline: Duration,
) -> Result<(u16, String, Vec<u8>)> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    let wire = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",body.len());
    socket.write_all(wire.as_bytes()).await?;
    let mut bytes = Vec::new();
    timeout(deadline, socket.read_to_end(&mut bytes)).await??;
    let split = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("invalid HTTP response")?;
    let head = String::from_utf8(bytes[..split].to_vec())?;
    let status = head
        .split_whitespace()
        .nth(1)
        .context("missing status")?
        .parse()?;
    Ok((status, head, bytes[split + 4..].to_vec()))
}

async fn wait_for_guard_user_lock(pool: &PgPool) -> Result<()> {
    timeout(Duration::from_secs(8), async {
        loop {
            let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE 'SELECT id FROM users WHERE id=$1 AND status=%')").fetch_one(pool).await?;
            if waiting { return Ok::<(), sqlx::Error>(()); }
            sleep(Duration::from_millis(25)).await;
        }
    }).await.context("mutation did not wait for user lock")??;
    Ok(())
}

fn database_url(input: &str) -> Result<url::Url> {
    let url = url::Url::parse(input).map_err(|_| anyhow::anyhow!("invalid test database URL"))?;
    let rest = input.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    let (authority, raw_path) = rest.split_once('/').unwrap_or(("", ""));
    let authority = authority.rsplit('@').next().unwrap_or("");
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && host == "127.0.0.1"
            && (port.is_empty() || port.bytes().all(|b| b.is_ascii_digit()))
            && url.host_str() == Some("127.0.0.1")
            && raw_path == "mint_library_test"
            && url.path() == "/mint_library_test"
            && url.query().is_none()
            && url.fragment().is_none(),
        "API_TEST_DATABASE_URL must target literal 127.0.0.1 and exact mint_library_test, without query or fragment"
    );
    Ok(url)
}

#[test]
fn test_database_url_restrictions() {
    for bad in [
        "postgres://u:p@localhost:55439/mint_library_test",
        "postgres://u:p@127.1:55439/mint_library_test",
        "postgres://u:p@127.0.0.1:55439/mint_library_test_other",
        "postgres://u:p@127.0.0.1:55439/other/../mint_library_test",
        "postgres://u:p@127.0.0.1:55439/mint_library_test?host=example.com",
    ] {
        assert!(database_url(bad).is_err());
    }
    assert!(database_url("postgres://u:p@127.0.0.1:55439/mint_library_test").is_ok());
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

fn with_picture(mp3: &[u8], image: &[u8]) -> Vec<u8> {
    let skip = if mp3.starts_with(b"ID3") {
        10 + mp3[6..10]
            .iter()
            .fold(0usize, |n, b| (n << 7) | usize::from(*b))
    } else {
        0
    };
    let mut frame = b"\0image/png\0\x03\0".to_vec();
    frame.extend_from_slice(image);
    let mut tag = b"APIC".to_vec();
    tag.extend_from_slice(&(frame.len() as u32).to_be_bytes());
    tag.extend_from_slice(&[0, 0]);
    tag.extend_from_slice(&frame);
    let length = tag.len();
    let mut result = vec![
        b'I',
        b'D',
        b'3',
        3,
        0,
        0,
        ((length >> 21) & 127) as u8,
        ((length >> 14) & 127) as u8,
        ((length >> 7) & 127) as u8,
        (length & 127) as u8,
    ];
    result.extend_from_slice(&tag);
    result.extend_from_slice(&mp3[skip..]);
    result
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL and task-owned Redis and media binaries"]
async fn public_artwork_process_contract() -> Result<()> {
    let mut db_url = database_url(&std::env::var("API_TEST_DATABASE_URL")?)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(db_url.as_str())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_api_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        db_url.set_path(&db);
        let pool = PgPoolOptions::new().max_connections(4).connect(db_url.as_str()).await?;
        migrate(&pool).await?;
        let dir = std::env::current_dir()?.join(format!("test-fixture-{}-{nonce}",std::process::id()));
        std::fs::create_dir(&dir)?;
        let fixture = Fixture(dir);
        let rp = port()?; let mp = port()?; let ap = port()?;
        let _redis = Process(Command::new(std::env::var("API_TEST_REDIS_SERVER")?).args(["--bind","127.0.0.1","--port",&rp.to_string(),"--save","","--appendonly","no"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let _media = Process(Command::new(std::env::var("API_TEST_MEDIA")?).env_remove("MEDIA_MP3_CACHE_DIR").env_remove("MEDIA_MP3_FFMPEG").env("MUSIC_DIR",&fixture.0).env("MEDIA_GRPC_LISTEN",format!("127.0.0.1:{mp}")).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(rp).await?; ready(mp).await?;
        let mut api = Process(Command::new(env!("CARGO_BIN_EXE_mint-native-api")).env_remove("MINT_API_BROWSER_AUDIO").env_remove("MINT_SIGNING_SECRET").env("DATABASE_URL",db_url.as_str()).env("REDIS_URL",format!("redis://127.0.0.1:{rp}/")).env("MEDIA_GRPC_URL",format!("http://127.0.0.1:{mp}")).env("EXISTING_MUSIC_DIR",&fixture.0).env("PUBLIC_URL","https://allowed.example").env("LISTEN",format!("127.0.0.1:{ap}")).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(ap).await?;
        let mp3 = include_bytes!("../../media-rs/tests/fixtures/fixture.mp3");
        let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a0u0AAAAASUVORK5CYII=")?;
        std::fs::write(fixture.0.join("cover.mp3"), with_picture(mp3, &png))?;
        std::fs::write(fixture.0.join("empty.mp3"), mp3)?;
        let cover = fixture.0.join("cover.mp3").to_string_lossy().to_string();
        let empty = fixture.0.join("empty.mp3").to_string_lossy().to_string();
        sqlx::query("INSERT INTO tracks(id,title,artist,existing_library_key,existing_file_path,stage) VALUES
            ('00000000-0000-4000-8000-000000000006','Cover','Artist','mint-fs:cover.mp3',$1,'ready'),
            ('00000000-0000-4000-8000-000000000007','Empty','Artist','mint-fs:empty.mp3',$2,'ready'),
            ('00000000-0000-4000-8000-000000000008','Mismatch','Artist','mint-fs:wrong.mp3',$1,'ready')")
            .bind(&cover).bind(&empty).execute(&pool).await?;
        let artwork = "/api/artwork/00000000-0000-4000-8000-000000000006";
        let image = request(ap,"GET",artwork,"","").await?;
        ensure!(image.0 == 200 && image.2 == png && image.1.to_ascii_lowercase().contains("content-type: image/png") && image.1.to_ascii_lowercase().contains("cache-control: public, max-age=300"), "embedded artwork failed");
        let etag = image.1.lines().find_map(|line| line.strip_prefix("etag: ")).context("missing etag")?.trim();
        let head = request(ap,"HEAD",artwork,"","").await?;
        ensure!(head.0 == 200 && head.2.is_empty() && head.1.contains(etag), "artwork HEAD failed");
        let cached = request(ap,"GET",artwork,&format!("If-None-Match: {etag}\r\n"),"").await?;
        ensure!(cached.0 == 304 && cached.2.is_empty() && !cached.1.to_ascii_lowercase().contains("content-length:"), "artwork revalidation failed");
        ensure!(request(ap,"GET","/api/artwork/00000000-0000-4000-8000-000000000007","","").await?.0 == 404);
        ensure!(request(ap,"GET","/api/artwork/00000000-0000-4000-8000-000000000008","","").await?.0 == 404);
        ensure!(request(ap,"GET","/api/artwork/00000000-0000-4000-8000-000000000003","","").await?.0 == 404);
        ensure!(request(ap,"GET",&format!("{artwork}?variant=artist"),"","").await?.0 == 404);
        ensure!(request(ap,"GET",&format!("{artwork}?variant=unknown"),"","").await?.0 == 400);
        ensure!(request(ap,"GET","/api/artwork/not-a-uuid","","").await?.0 == 400);
        std::fs::write(fixture.0.join("bad.mp3"), with_picture(mp3, b"<svg/>"))?;
        sqlx::query("INSERT INTO tracks(id,title,artist,existing_library_key,existing_file_path,stage) VALUES ('00000000-0000-4000-8000-000000000009','Bad image','Artist','mint-fs:bad.mp3',$1,'ready')")
            .bind(fixture.0.join("bad.mp3").to_string_lossy().to_string()).execute(&pool).await?;
        ensure!(request(ap,"GET","/api/artwork/00000000-0000-4000-8000-000000000009","","").await?.0 == 503);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../media-rs/tests/fixtures/fixture.mp3"), fixture.0.join("link.mp3"))?;
            sqlx::query("INSERT INTO tracks(id,title,artist,existing_library_key,existing_file_path,stage) VALUES ('00000000-0000-4000-8000-000000000010','Link','Artist','mint-fs:link.mp3',$1,'ready')")
                .bind(fixture.0.join("link.mp3").to_string_lossy().to_string()).execute(&pool).await?;
            ensure!(request(ap,"GET","/api/artwork/00000000-0000-4000-8000-000000000010","","").await?.0 == 503);
        }
        #[cfg(unix)]
        {
            ensure!(Command::new("kill").args(["-TERM", &api.0.id().to_string()]).status()?.success(), "SIGTERM failed");
            let status = timeout(Duration::from_secs(8), async {
                loop {
                    if let Some(status) = api.0.try_wait()? { break Ok::<_, std::io::Error>(status); }
                    sleep(Duration::from_millis(50)).await;
                }
            }).await??;
            ensure!(status.success(), "API did not shut down gracefully");
        }
        pool.close().await;
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    admin.close().await;
    result
}

fn synthetic_wav(seconds: u32) -> Vec<u8> {
    let data_len = 8_000 * seconds * 2;
    let mut wav = Vec::with_capacity(data_len as usize + 44);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&8_000u32.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.resize(data_len as usize + 44, 0);
    wav
}

async fn wait_for_file(path: &std::path::Path) -> Result<()> {
    timeout(Duration::from_secs(8), async {
        while !path.exists() {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .context("converter did not start")
}

async fn wait_for_exit(pid: u32) -> Result<()> {
    timeout(Duration::from_secs(5), async {
        while std::path::Path::new(&format!("/proc/{pid}")).exists() {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .context("converter was not promptly cancelled")
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL, task-owned Redis/media, Linux O_TMPFILE and FFmpeg"]
async fn real_mp3_process_contract() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut db_url = database_url(&std::env::var("API_TEST_DATABASE_URL")?)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(db_url.as_str())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_api_mp3_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        db_url.set_path(&db);
        let pool = PgPoolOptions::new().max_connections(4).connect(db_url.as_str()).await?;
        migrate(&pool).await?;
        let hash = "$argon2id$v=19$m=19456,t=2,p=1$FluA6vs3xpXTbc+fZwBSoQ$EW9n4W2xnKsPSpR/b8un2yQbDc4fT3pg2qsb5KhiX5Y";
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES ('00000000-0000-4000-8000-000000000001','user@example.com','Test',$1,'active')").bind(hash).execute(&pool).await?;
        let fixture = Fixture(std::env::current_dir()?.join(format!("test-mp3-{}-{nonce}",std::process::id())));
        std::fs::create_dir(&fixture.0)?;
        let root = fixture.0.join("root");
        let acquired_root = fixture.0.join("acquired");
        let cache = fixture.0.join("cache");
        let slow_cache = fixture.0.join("slow-cache");
        let unconfigured_cache = fixture.0.join("unconfigured-cache");
        for dir in [&root,&acquired_root,&cache,&slow_cache,&unconfigured_cache] {
            std::fs::create_dir(dir)?;
            std::fs::set_permissions(dir,std::fs::Permissions::from_mode(0o700))?;
        }
        let wav = synthetic_wav(1);
        std::fs::write(root.join("synthetic.wav"),&wav)?;
        let mut acquired_wav = wav.clone();
        acquired_wav[44] = 77;
        std::fs::write(acquired_root.join("synthetic.wav"),&acquired_wav)?;
        std::fs::write(acquired_root.join("slow.wav"),synthetic_wav(60))?;
        let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a0u0AAAAASUVORK5CYII=")?;
        std::fs::write(acquired_root.join("cover.mp3"),with_picture(include_bytes!("../../media-rs/tests/fixtures/fixture.mp3"), &png))?;
        std::fs::write(root.join("indexed-cover.mp3"),with_picture(include_bytes!("../../media-rs/tests/fixtures/fixture.mp3"), &png))?;
        std::os::unix::fs::symlink(root.join("synthetic.wav"),acquired_root.join("link.wav"))?;
        std::fs::write(root.join("slow.wav"),synthetic_wav(60))?;
        std::fs::write(root.join("slow2.wav"),synthetic_wav(60))?;
        std::fs::write(root.join("bad.wav"),b"not audio")?;
        for (id,name) in [("00000000-0000-4000-8000-000000000002","synthetic.wav"),("00000000-0000-4000-8000-000000000003","slow.wav"),("00000000-0000-4000-8000-000000000004","bad.wav"),("00000000-0000-4000-8000-000000000005","slow2.wav")] {
            sqlx::query("INSERT INTO tracks(id,title,artist,existing_library_key,existing_file_path,stage,ready_at) VALUES($1,'Synthetic','Test',$2,$3,'ready',now())")
                .bind(uuid::Uuid::parse_str(id)?).bind(format!("mint-fs:{name}")).bind(root.join(name).to_string_lossy().to_string()).execute(&pool).await?;
        }
        sqlx::query("INSERT INTO tracks(id,title,artist,existing_library_key,existing_file_path,stage) VALUES ('00000000-0000-4000-8000-000000000012','Unsupported indexed','Test','mint-fs:unsupported.txt',$1,'ready')")
            .bind(root.join("unsupported.txt").to_string_lossy().to_string()).execute(&pool).await?;
        sqlx::query("INSERT INTO tracks(id,title,artist,file_path,stage,ready_at) VALUES ('00000000-0000-4000-8000-000000000006','Acquired','Test',$1,'ready',now()),('00000000-0000-4000-8000-00000000000a','Uppercase','Test','/private/acquired.flac','ready',now()),('00000000-0000-4000-8000-00000000000b','Cover','Test',$2,'ready',now()),('00000000-0000-4000-8000-00000000000d','Link','Test',$3,'ready',now()),('00000000-0000-4000-8000-00000000000e','Traversal','Test',$4,'ready',now()),('00000000-0000-4000-8000-000000000010','Slow acquired','Test',$5,'ready',now()),('00000000-0000-4000-8000-000000000011','Unsupported format','Test',$6,'ready',now())")
            .bind(acquired_root.join("synthetic.wav").to_string_lossy().to_string())
            .bind(acquired_root.join("cover.mp3").to_string_lossy().to_string())
            .bind(acquired_root.join("link.wav").to_string_lossy().to_string())
            .bind(format!("{}/../root/synthetic.wav", acquired_root.display()))
            .bind(acquired_root.join("slow.wav").to_string_lossy().to_string())
            .bind(acquired_root.join("unsupported.txt").to_string_lossy().to_string())
            .execute(&pool).await?;
        sqlx::query("INSERT INTO tracks(id,title,artist,existing_library_key,existing_file_path,file_path,stage) VALUES ('00000000-0000-4000-8000-00000000000c','Precedence','Test','mint-fs:other.wav',$1,$2,'ready'),('00000000-0000-4000-8000-00000000000f','Fallback','Test',NULL,$2,NULL,'ready')")
            .bind(root.join("synthetic.wav").to_string_lossy().to_string())
            .bind(acquired_root.join("synthetic.wav").to_string_lossy().to_string())
            .execute(&pool).await?;
        sqlx::query("UPDATE tracks SET existing_library_key='mint-fs:indexed-cover.mp3',existing_file_path=$1 WHERE id='00000000-0000-4000-8000-00000000000e'")
            .bind(root.join("indexed-cover.mp3").to_string_lossy().to_string()).execute(&pool).await?;
        let ffmpeg = std::fs::canonicalize(std::env::var("API_TEST_FFMPEG")?)?;
        let marker = fixture.0.join("ffmpeg.pid");
        let log = fixture.0.join("started-pids");
        let script = fixture.0.join("slow-ffmpeg");
        let quote = |value: &std::path::Path| format!("'{}'",value.to_string_lossy().replace('\'',"'\\''"));
        std::fs::write(&script,format!("#!/bin/sh\nprintf '%s' \"$$\" > {}\nprintf '%s\\n' \"$$\" >> {}\nexec {} -re \"$@\"\n",quote(&marker),quote(&log),quote(&ffmpeg)))?;
        std::fs::set_permissions(&script,std::fs::Permissions::from_mode(0o700))?;
        let rp = port()?; let mp = port()?; let sp = port()?; let dp = port()?; let up = port()?; let ap = port()?; let sap = port()?; let dap = port()?; let uap = port()?; let off_ap = port()?; let no_acq_ap = port()?;
        let _redis = Process(Command::new(std::env::var("API_TEST_REDIS_SERVER")?).args(["--bind","127.0.0.1","--port",&rp.to_string(),"--save","","--appendonly","no"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let media_binary = std::env::var("API_TEST_MEDIA")?;
        let _media = Process(Command::new(&media_binary).env("MUSIC_DIR",&root).env("MEDIA_ACQUIRED_DIR",&acquired_root).env("MEDIA_GRPC_LISTEN",format!("127.0.0.1:{mp}")).env("MEDIA_MP3_CACHE_DIR",&cache).env("MEDIA_MP3_FFMPEG",&ffmpeg).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let _slow_media = Process(Command::new(&media_binary).env("MUSIC_DIR",&root).env("MEDIA_ACQUIRED_DIR",&acquired_root).env("MEDIA_GRPC_LISTEN",format!("127.0.0.1:{sp}")).env("MEDIA_MP3_CACHE_DIR",&slow_cache).env("MEDIA_MP3_FFMPEG",&script).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let _disabled = Process(Command::new(&media_binary).env("MUSIC_DIR",&root).env("MEDIA_GRPC_LISTEN",format!("127.0.0.1:{dp}")).env_remove("MEDIA_MP3_CACHE_DIR").env_remove("MEDIA_MP3_FFMPEG").stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let _unconfigured = Process(Command::new(&media_binary).env("MUSIC_DIR",&root).env_remove("MEDIA_ACQUIRED_DIR").env("MEDIA_GRPC_LISTEN",format!("127.0.0.1:{up}")).env("MEDIA_MP3_CACHE_DIR",&unconfigured_cache).env("MEDIA_MP3_FFMPEG",&ffmpeg).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        for p in [rp,mp,sp,dp,up] { ready(p).await?; }
        let start_api = |api_port: u16, media_port: u16, browser_audio: bool, use_acquired: bool| -> Result<Process> {
            let mut command = Command::new(env!("CARGO_BIN_EXE_mint-native-api"));
            command.env("DATABASE_URL",db_url.as_str()).env("REDIS_URL",format!("redis://127.0.0.1:{rp}/")).env("MEDIA_GRPC_URL",format!("http://127.0.0.1:{media_port}")).env("EXISTING_MUSIC_DIR",&root).env("PUBLIC_URL","https://allowed.example").env("ALLOWED_ORIGINS","https://alternate.example/some/path").env("LISTEN",format!("127.0.0.1:{api_port}")).stdout(Stdio::null()).stderr(Stdio::null());
            if browser_audio { command.env("MINT_API_BROWSER_AUDIO","true"); } else { command.env_remove("MINT_API_BROWSER_AUDIO"); }
            if use_acquired { command.env("MINT_API_ACQUIRED_DIR",&acquired_root); } else { command.env_remove("MINT_API_ACQUIRED_DIR"); }
            Ok(Process(command.spawn()?))
        };
        let _api = start_api(ap,mp,true,true)?; let _slow_api = start_api(sap,sp,true,true)?; let _disabled_api = start_api(dap,dp,true,true)?; let _unconfigured_api = start_api(uap,up,true,true)?; let _off_api = start_api(off_ap,mp,false,false)?;
        let _no_acq_api = start_api(no_acq_ap,mp,true,false)?;
        for p in [ap,sap,dap,uap,off_ap,no_acq_ap] { ready(p).await?; }
        let invalid_flag = Command::new(env!("CARGO_BIN_EXE_mint-native-api")).env("MINT_API_BROWSER_AUDIO","1").stdout(Stdio::null()).stderr(Stdio::null()).status()?;
        ensure!(!invalid_flag.success(), "invalid browser audio flag accepted");
        let bearer = "Authorization: Bearer retired-client-token\r\n";
        let web_token = "test+web-session";
        let web_hash = hex::encode(Sha256::digest(web_token.as_bytes()));
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES ($1,'00000000-0000-4000-8000-000000000001',now()+interval '1 hour','browser')").bind(&web_hash).execute(&pool).await?;
        let cookie = "Cookie: other=1; mint_session=test%2Bweb-session\r\n";
        let web_audio = "/api/player/audio/00000000-0000-4000-8000-000000000002";
        let browser_session = "/api/player/session";
        let browser_items = "/api/player/items";
        let item_body = r#"{"ids":["00000000-0000-4000-8000-000000000002","00000000-0000-4000-8000-000000000004","00000000-0000-4000-8000-000000000002"]}"#;
        let browser_headers = format!("{cookie}Origin: https://allowed.example\r\nContent-Type: application/json\r\n");
        ensure!(request(off_ap,"GET",browser_session,cookie,"").await?.0 == 404);
        ensure!(request(off_ap,"POST",browser_items,&browser_headers,item_body).await?.0 == 404);
        let session_response = request(ap,"GET",browser_session,cookie,"").await?;
        ensure!(session_response.0 == 200 && session_response.1.to_ascii_lowercase().contains("cache-control: private, no-store") && serde_json::from_slice::<serde_json::Value>(&session_response.2)? == serde_json::json!({"memberId":"00000000-0000-4000-8000-000000000001"}));
        let denied_session = request(ap,"GET",browser_session,"","").await?;
        ensure!(denied_session.0 == 401 && serde_json::from_slice::<serde_json::Value>(&denied_session.2)?["error"] == "Playback access has expired. Sign in again.");
        ensure!(request(ap,"POST",browser_items,"Origin: https://allowed.example\r\n",item_body).await?.0 == 401);
        for origin in ["", "Origin: https://evil.example\r\n", "Origin: null\r\n", "Origin: https://native-only.example\r\n", "Origin: https://allowed.example\r\nOrigin: https://evil.example\r\n"] {
            let result = request(ap,"POST",browser_items,&format!("{cookie}{origin}"),item_body).await?;
            ensure!(result.0 == 403 && result.1.to_ascii_lowercase().contains("cache-control: private, no-store"), "unapproved origin accepted");
        }
        let items_response = request(ap,"POST",browser_items,&browser_headers,item_body).await?;
        ensure!(items_response.0 == 200 && items_response.1.to_ascii_lowercase().contains("cache-control: private, no-store") && !items_response.1.to_ascii_lowercase().contains("access-control-allow-origin"));
        let items: serde_json::Value = serde_json::from_slice(&items_response.2)?;
        ensure!(items["items"][0] == items["items"][2] && items["items"][1]["id"] == "00000000-0000-4000-8000-000000000004", "browser item order");
        ensure!(request(ap,"POST",browser_items,&format!("{cookie}Origin: https://alternate.example\r\n"),item_body).await?.0 == 200);
        for body in [r#"{}"#,r#"{"ids":[]}"#,r#"{"ids":["not-a-uuid"]}"#,r#"{"ids":["00000000-0000-0000-0000-000000000001"]}"#] {
            let result = request(ap,"POST",browser_items,&browser_headers,body).await?;
            ensure!(result.0 == 400 && serde_json::from_slice::<serde_json::Value>(&result.2)?["error"] == "Invalid track queue");
        }
        let invalid_json = request(ap,"POST",browser_items,&browser_headers,"{").await?;
        ensure!(invalid_json.0 == 400 && serde_json::from_slice::<serde_json::Value>(&invalid_json.2)?["error"] == "Invalid JSON or queue exceeds its 2 MB limit");
        ensure!(request(ap,"POST",browser_items,&browser_headers,&" ".repeat(2_000_001)).await?.0 == 413);
        ensure!(request(ap,"POST",browser_items,&browser_headers,r#"{"ids":["00000000-0000-4000-8000-000000000099"]}"#).await?.0 == 409);
        let acquired = r#"{"ids":["00000000-0000-4000-8000-000000000006"]}"#;
        let acquired_result = request(ap,"POST",browser_items,&browser_headers,acquired).await?;
        let acquired_body: serde_json::Value = serde_json::from_slice(&acquired_result.2)?;
        ensure!(acquired_result.0 == 200 && acquired_body["items"][0]["id"] == "00000000-0000-4000-8000-000000000006" && acquired_body["items"][0].get("thumb").is_none() && !String::from_utf8_lossy(&acquired_result.2).contains("/private/"));
        ensure!(request(no_acq_ap,"POST",browser_items,&browser_headers,acquired).await?.0 == 409);
        let base = acquired_root.to_str().context("non-UTF8 acquired fixture")?;
        let remaining = 4097usize.checked_sub(base.len() + 1).context("fixture path too long")?;
        let mut boundary = format!("{base}/{}{}", "a/".repeat((remaining - 1) / 2), if remaining % 2 == 0 { "aa" } else { "a" });
        ensure!(boundary.len() == 4097);
        // Use an audio extension while keeping the exact byte limit.
        boundary.replace_range(boundary.len()-4..,".wav");
        sqlx::query("INSERT INTO tracks(id,title,artist,file_path,stage) VALUES ('00000000-0000-4000-8000-000000000013','Boundary','Test',$1,'ready')").bind(&boundary).execute(&pool).await?;
        let boundary_body = r#"{"ids":["00000000-0000-4000-8000-000000000013"]}"#;
        ensure!(request(ap,"POST",browser_items,&browser_headers,boundary_body).await?.0 == 200);
        boundary.insert(boundary.len()-4,'x');
        sqlx::query("UPDATE tracks SET file_path=$1 WHERE id='00000000-0000-4000-8000-000000000013'").bind(&boundary).execute(&pool).await?;
        ensure!(request(ap,"POST",browser_items,&browser_headers,boundary_body).await?.0 == 409);
        let both = r#"{"ids":["00000000-0000-4000-8000-00000000000c","00000000-0000-4000-8000-00000000000f","00000000-0000-4000-8000-000000000002","00000000-0000-4000-8000-00000000000c"]}"#;
        let browser_both = request(ap,"POST",browser_items,&browser_headers,both).await?;
        ensure!(browser_both.0 == 200);
        let both_body: serde_json::Value = serde_json::from_slice(&browser_both.2)?;
        ensure!(both_body["items"][0] == both_body["items"][3]);
        for id in ["00000000-0000-4000-8000-00000000000a","00000000-0000-4000-8000-00000000000e","00000000-0000-4000-8000-000000000011","00000000-0000-4000-8000-000000000012"] {
            let body = format!(r#"{{"ids":["00000000-0000-4000-8000-000000000002","{id}"]}}"#);
            ensure!(request(ap,"POST",browser_items,&browser_headers,&body).await?.0 == 409);
        }
        // The resolver checks mapping only; media remains authoritative for symlinks.
        let link = r#"{"ids":["00000000-0000-4000-8000-00000000000d"]}"#;
        ensure!(request(ap,"POST",browser_items,&browser_headers,link).await?.0 == 200);
        let traversal = r#"{"ids":["00000000-0000-4000-8000-00000000000e"]}"#;
        sqlx::query("UPDATE tracks SET title=repeat('x ',32769),file_path=repeat('x',2000000) WHERE id='00000000-0000-4000-8000-00000000000e'").execute(&pool).await.context("create oversized selected fixture")?;
        ensure!(request(ap,"POST",browser_items,&browser_headers,traversal).await?.0 == 409);
        let unsafe_audio = "/api/player/audio/00000000-0000-4000-8000-00000000000e";
        let unsafe_artwork = "/api/artwork/00000000-0000-4000-8000-00000000000e";
        let unsafe_result = request(ap,"GET",unsafe_audio,cookie,"").await?;
        ensure!(unsafe_result.0 == 503 && unsafe_result.2 != std::fs::read(root.join("indexed-cover.mp3"))?, "oversized selection fell back to indexed audio");
        let unsafe_result = request(ap,"GET",unsafe_artwork,"","").await?;
        ensure!(unsafe_result.0 == 503 && unsafe_result.2 != png, "oversized selection fell back to indexed artwork");
        sqlx::query("UPDATE tracks SET title='Traversal',file_path=$1 WHERE id='00000000-0000-4000-8000-00000000000e'").bind(format!("{}/../root/synthetic.wav", acquired_root.display())).execute(&pool).await?;
        sqlx::query("UPDATE tracks SET existing_library_key=repeat('y',8192),existing_file_path=repeat('x',2000000) WHERE id='00000000-0000-4000-8000-00000000000c'").execute(&pool).await.context("create oversized unused upgrade fixture")?;
        let upgrade = r#"{"ids":["00000000-0000-4000-8000-00000000000c"]}"#;
        ensure!(request(ap,"POST",browser_items,&browser_headers,upgrade).await?.0 == 200);
        let upgraded = request(ap,"GET","/api/player/audio/00000000-0000-4000-8000-00000000000c",cookie,"").await?;
        ensure!(upgraded.0 == 200 && upgraded.2 == acquired_wav, "unused oversized indexed fields prevented acquired audio");
        sqlx::query("UPDATE tracks SET existing_library_key='mint-fs:other.wav',existing_file_path=$1 WHERE id='00000000-0000-4000-8000-00000000000c'").bind(root.join("synthetic.wav").to_string_lossy().to_string()).execute(&pool).await?;
        sqlx::query("UPDATE tracks SET existing_library_key=repeat('z',8192),existing_file_path=repeat('x',2000000) WHERE id='00000000-0000-4000-8000-00000000000b'").execute(&pool).await.context("create oversized unused artwork fixture")?;
        let acquired_artwork = request(ap,"GET","/api/artwork/00000000-0000-4000-8000-00000000000b","","").await?;
        ensure!(acquired_artwork.0 == 200 && acquired_artwork.2 == png, "unused oversized indexed fields prevented acquired artwork");
        sqlx::query("UPDATE tracks SET existing_library_key=NULL,existing_file_path=NULL WHERE id='00000000-0000-4000-8000-00000000000b'").execute(&pool).await?;
        sqlx::query("UPDATE tracks SET existing_file_path=repeat('x',2000000) WHERE id='00000000-0000-4000-8000-00000000000f'").execute(&pool).await?;
        let fallback = r#"{"ids":["00000000-0000-4000-8000-00000000000f"]}"#;
        ensure!(request(ap,"POST",browser_items,&browser_headers,fallback).await?.0 == 409);
        sqlx::query("UPDATE tracks SET existing_file_path=$1 WHERE id='00000000-0000-4000-8000-00000000000f'").bind(acquired_root.join("synthetic.wav").to_string_lossy().to_string()).execute(&pool).await?;
        ensure!(request(ap,"POST",browser_items,&browser_headers,r#"{"ids":["00000000-0000-4000-8000-00000000000A"]}"#).await?.0 == 409);
        let acquired_id = "00000000-0000-4000-8000-000000000006";
        let acquired_web = format!("/api/player/audio/{acquired_id}");
        ensure!(request(ap,"GET",&acquired_web,"","").await?.0 == 401);
        for (path,headers) in [(&acquired_web,cookie)] {
            let result = request(ap,"GET",path,headers,"").await?;
            ensure!(result.0 == 200 && result.2 == acquired_wav, "wrong acquired root or payload");
            let head = request(ap,"HEAD",path,headers,"").await?;
            ensure!(head.0 == 200 && head.2.is_empty() && head.1.to_ascii_lowercase().contains(&format!("content-length: {}",acquired_wav.len())));
            let part = request(ap,"GET",path,&format!("{headers}Range: bytes=0-9\r\n"),"").await?;
            ensure!(part.0 == 206 && part.2 == acquired_wav[..10]);
        }
        for (path,headers) in [(&acquired_web,cookie)] {
            let converted = format!("{path}?format=mp3");
            let full = request(ap,"GET",&converted,headers,"").await?;
            ensure!(full.0 == 200 && !full.2.is_empty(), "acquired conversion failed at {path}: {}", full.0);
            let head = request(ap,"HEAD",&converted,headers,"").await?;
            ensure!(head.0 == 200 && head.2.is_empty() && head.1.to_ascii_lowercase().contains(&format!("content-length: {}",full.2.len())));
            let part = request(ap,"GET",&converted,&format!("{headers}Range: bytes=0-9\r\n"),"").await?;
            ensure!(part.0 == 206 && part.2 == full.2[..10]);
        }
        for id in ["00000000-0000-4000-8000-00000000000c","00000000-0000-4000-8000-00000000000f"] {
            let response = request(ap,"GET",&format!("/api/player/audio/{id}"),cookie,"").await?;
            ensure!(response.0 == 200 && response.2 == acquired_wav, "selected file precedence or existing path fallback failed");
        }
        ensure!(request(off_ap,"GET",&acquired_web,cookie,"").await?.0 == 503, "API acquired root was not opt-in");
        ensure!(request(uap,"GET",&acquired_web,cookie,"").await?.0 == 503, "media acquired root was not opt-in");
        ensure!(request(uap,"GET",&format!("{acquired_web}?format=mp3"),cookie,"").await?.0 == 503);
        for id in ["00000000-0000-4000-8000-00000000000a","00000000-0000-4000-8000-00000000000d","00000000-0000-4000-8000-00000000000e"] {
            let response = request(ap,"GET",&format!("/api/player/audio/{id}"),cookie,"").await?;
            ensure!(response.0 == 503 && !String::from_utf8_lossy(&response.2).contains("synthetic"), "unsafe path was exposed");
        }
        let art_id = "00000000-0000-4000-8000-00000000000b";
        let art = format!("/api/artwork/{art_id}");
        ensure!(request(ap,"GET",&art,"","").await?.2 == png);
        ensure!(request(ap,"HEAD",&art,"","").await?.0 == 200);
        ensure!(request(ap,"GET","/api/artwork/00000000-0000-4000-8000-00000000000d","","").await?.0 == 503);
        ensure!(request(off_ap,"GET",&art,"","").await?.0 == 503);
        ensure!(request(uap,"GET",&art,"","").await?.0 == 503);
        sqlx::query("UPDATE tracks SET file_path='' WHERE id='00000000-0000-4000-8000-00000000000e'").execute(&pool).await?;
        ensure!(request(ap,"GET","/api/player/audio/00000000-0000-4000-8000-00000000000e",cookie,"").await?.0 == 404, "empty selected path fell back");
        ensure!(request(ap,"POST",browser_items,&browser_headers,traversal).await?.0 == 409);
        ensure!(request(off_ap,"GET",web_audio,cookie,"").await?.0 == 404);
        for invalid in ["", "Cookie: mint_session=unknown\r\n", "Cookie: mint_session=%GG\r\n", "Cookie: mint_session=test%2Bweb-session; mint_session=other\r\n", "Cookie: mint_session=test%2Bweb-session\r\nCookie: mint_session=test%2Bweb-session\r\n"] {
            let denied = request(ap,"GET",web_audio,invalid,"").await?;
            ensure!(denied.0 == 401 && denied.1.to_ascii_lowercase().contains("cache-control: private, no-store"), "invalid browser cookie accepted");
        }
        ensure!(request(ap,"GET",web_audio,bearer,"").await?.0 == 401, "browser audio accepted a bearer");
        ensure!(request(ap,"POST",web_audio,cookie,"").await?.0 == 405);
        ensure!(request(ap,"GET","/api/player/audio/not-a-uuid",cookie,"").await?.0 == 400);
        ensure!(request(ap,"GET",&format!("{web_audio}?format=wav"),cookie,"").await?.0 == 400);
        ensure!(request(ap,"GET",&format!("{web_audio}?format=&format=bad"),cookie,"").await?.0 == 200);
        let expired_hash = hex::encode(Sha256::digest(b"expired-browser-token"));
        let revoked_hash = hex::encode(Sha256::digest(b"revoked-browser-token"));
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES ($1,'00000000-0000-4000-8000-000000000001',now()-interval '1 second','browser'),($2,'00000000-0000-4000-8000-000000000001',now()+interval '1 hour','browser')").bind(&expired_hash).bind(&revoked_hash).execute(&pool).await?;
        sqlx::query("DELETE FROM sessions WHERE id=$1").bind(&revoked_hash).execute(&pool).await?;
        for rejected in ["expired-browser-token","revoked-browser-token"] {
            ensure!(request(ap,"GET",web_audio,&format!("Cookie: mint_session={rejected}\r\n"),"").await?.0 == 401);
            ensure!(request(ap,"GET",&acquired_web,&format!("Cookie: mint_session={rejected}\r\n"),"").await?.0 == 401);
            ensure!(request(ap,"GET",browser_session,&format!("Cookie: mint_session={rejected}\r\n"),"").await?.0 == 401);
            ensure!(request(ap,"POST",browser_items,&format!("Cookie: mint_session={rejected}\r\nOrigin: https://allowed.example\r\n"),item_body).await?.0 == 401);
        }
        sqlx::query("UPDATE users SET status='disabled' WHERE id='00000000-0000-4000-8000-000000000001'").execute(&pool).await?;
        ensure!(request(ap,"GET",web_audio,cookie,"").await?.0 == 401);
        ensure!(request(ap,"GET",&acquired_web,cookie,"").await?.0 == 401);
        ensure!(request(ap,"GET",browser_session,cookie,"").await?.0 == 401);
        ensure!(request(ap,"POST",browser_items,&browser_headers,item_body).await?.0 == 401);
        sqlx::query("UPDATE users SET status='active' WHERE id='00000000-0000-4000-8000-000000000001'").execute(&pool).await?;
        let mut locked_tracks = pool.begin().await?;
        sqlx::query("LOCK TABLE tracks IN ACCESS EXCLUSIVE MODE").execute(&mut *locked_tracks).await?;
        let pending_headers = browser_headers.clone();
        let pending_items = tokio::spawn(async move { request(ap,"POST",browser_items,&pending_headers,item_body).await });
        timeout(Duration::from_secs(8),async {
            loop {
                let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE 'SELECT t.id,octet_length(t.title)%')").fetch_one(&pool).await?;
                if waiting { return Ok::<(),sqlx::Error>(()); }
                sleep(Duration::from_millis(25)).await;
            }
        }).await.context("browser item query did not block")??;
        sqlx::query("DELETE FROM sessions WHERE id=$1").bind(&web_hash).execute(&pool).await?;
        ensure!(timeout(Duration::from_secs(8),pending_items).await???.0 == 401, "browser items leaked after session revocation");
        locked_tracks.rollback().await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES ($1,'00000000-0000-4000-8000-000000000001',now()+interval '1 hour','browser')").bind(&web_hash).execute(&pool).await?;
        ensure!(request(ap,"GET",&format!("{web_audio}?format=mp3"),"","").await?.0 == 401);
        for (path,header) in [(web_audio,cookie)] {
            let original = request(ap,"GET",path,header,"").await?;
            ensure!(original.0 == 200 && original.2 == wav && original.1.to_ascii_lowercase().contains("content-type: audio/wav"));
            let head = request(ap,"HEAD",path,header,"").await?;
            ensure!(head.0 == 200 && head.2.is_empty() && head.1.to_ascii_lowercase().contains(&format!("content-length: {}",wav.len())));
            let part = request(ap,"GET",path,&format!("{header}Range: bytes=3-20\r\n"),"").await?;
            ensure!(part.0 == 206 && part.2 == wav[3..21]);
        }
        let requested_mp3 = format!("{web_audio}?format=mp3");
        let full = request(ap,"GET",&requested_mp3,cookie,"").await?;
        ensure!(full.0 == 200 && full.2.len() > 100 && full.1.to_ascii_lowercase().contains("content-type: audio/mpeg") && full.1.to_ascii_lowercase().contains("cache-control: private, no-store"));
        let web_mp3 = format!("{web_audio}?format=mp3");
        ensure!(request(ap,"GET",&format!("{web_mp3}&format=bad"),cookie,"").await?.0 == 200);
        for (path,header) in [(web_mp3.as_str(),cookie)] {
            let get = request(ap,"GET",path,header,"").await?;
            ensure!(get.0 == 200 && get.2 == full.2);
            let head = request(ap,"HEAD",path,header,"").await?;
            ensure!(head.0 == 200 && head.2.is_empty() && head.1.to_ascii_lowercase().contains(&format!("content-length: {}",full.2.len())));
            let part = request(ap,"GET",path,&format!("{header}Range: bytes=7-30\r\n"),"").await?;
            ensure!(part.0 == 206 && part.2 == full.2[7..31] && part.1.to_ascii_lowercase().contains(&format!("content-range: bytes 7-30/{}",full.2.len())));
            ensure!(request(ap,"GET",path,&format!("{header}Range: bytes=99999999-\r\n"),"").await?.0 == 416);
        }
        for (format, kind) in [("opus", "audio/ogg"), ("mp3-small", "audio/mpeg")] {
            let path = format!("{web_audio}?format={format}");
            let small = request(ap,"GET",&path,cookie,"").await?;
            ensure!(small.0 == 200 && !small.2.is_empty() && small.2 != full.2 && small.1.to_ascii_lowercase().contains(&format!("content-type: {kind}")), "small copy failed: {format}");
            let head = request(ap,"HEAD",&path,cookie,"").await?;
            ensure!(head.0 == 200 && head.2.is_empty());
            ensure!(request(ap,"GET",&path,"","").await?.0 == 401);
        }
        ensure!(request(dap,"GET",&requested_mp3,cookie,"").await?.0 == 503);
        drop(_disabled);
        ensure!(request(dap,"GET",&requested_mp3,cookie,"").await?.0 == 503);
        let failed_conversion = request(ap,"GET","/api/player/audio/00000000-0000-4000-8000-000000000004?format=mp3",cookie,"").await?;
        ensure!(failed_conversion.0 == 422 && !String::from_utf8_lossy(&failed_conversion.2).contains("bad.wav") && !String::from_utf8_lossy(&failed_conversion.2).contains(&*root.to_string_lossy()));

        let slow_audio = "/api/player/audio/00000000-0000-4000-8000-000000000010?format=mp3";
        let pending_auth = cookie.to_owned();
        let pending = tokio::spawn(async move { request_timed(sap,"GET",slow_audio,&pending_auth,"",Duration::from_secs(30)).await });
        wait_for_file(&marker).await?;
        let pid: u32 = std::fs::read_to_string(&marker)?.parse()?;
        sleep(Duration::from_secs(16)).await;
        ensure!(!pending.is_finished(), "conversion was stopped by the original short read timeout");
        sqlx::query("UPDATE users SET status='disabled' WHERE id='00000000-0000-4000-8000-000000000001'").execute(&pool).await?;
        ensure!(timeout(Duration::from_secs(8),pending).await???.0 == 401, "revocation did not stop pending conversion");
        wait_for_exit(pid).await.context("revoked conversion")?;
        sqlx::query("UPDATE users SET status='active' WHERE id='00000000-0000-4000-8000-000000000001'").execute(&pool).await?;
        std::fs::remove_file(&marker)?;
        let mut client = TcpStream::connect(("127.0.0.1",sap)).await?;
        client.write_all(format!("GET {slow_audio} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{cookie}\r\n").as_bytes()).await?;
        wait_for_file(&marker).await?;
        let pid: u32 = std::fs::read_to_string(&marker)?.parse()?;
        drop(client);
        wait_for_exit(pid).await.context("disconnected conversion")?;
        std::fs::remove_file(&marker)?;
        let cookie_pending = tokio::spawn(async move { request(sap,"GET","/api/player/audio/00000000-0000-4000-8000-000000000003?format=mp3",cookie,"").await });
        wait_for_file(&marker).await?;
        let pid: u32 = std::fs::read_to_string(&marker)?.parse()?;
        sqlx::query("DELETE FROM sessions WHERE id=$1").bind(&web_hash).execute(&pool).await?;
        ensure!(timeout(Duration::from_secs(8),cookie_pending).await???.0 == 401, "cookie revocation did not stop pending conversion");
        wait_for_exit(pid).await.context("revoked cookie conversion")?;
        ensure!(request(ap,"GET",web_audio,cookie,"").await?.0 == 401);
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES ($1,'00000000-0000-4000-8000-000000000001',now()+interval '1 hour')").bind(&web_hash).execute(&pool).await?;
        std::fs::remove_file(&log)?;
        let mut first = TcpStream::connect(("127.0.0.1",sap)).await?;
        first.write_all(format!("GET {slow_audio} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{cookie}\r\n").as_bytes()).await?;
        let mut second = TcpStream::connect(("127.0.0.1",sap)).await?;
        second.write_all(format!("GET /api/player/audio/00000000-0000-4000-8000-000000000005?format=mp3 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{cookie}\r\n").as_bytes()).await?;
        let pids: Vec<u32> = timeout(Duration::from_secs(8),async {
            loop {
                let values: Vec<u32> = std::fs::read_to_string(&log).unwrap_or_default().lines().filter_map(|line| line.parse().ok()).collect();
                if values.len() >= 2 { break values; }
                sleep(Duration::from_millis(25)).await;
            }
        }).await.context("both conversions did not start")?;
        let busy = request(sap,"GET",&requested_mp3,cookie,"").await?;
        ensure!(busy.0 == 503 && String::from_utf8_lossy(&busy.2).contains("busy"), "conversion saturation did not fail explicitly");
        drop(first); drop(second);
        for pid in pids { wait_for_exit(pid).await.context("cancelled busy fixture")?; }
        ensure!(std::fs::read_dir(&cache)?.next().is_none() && std::fs::read_dir(&slow_cache)?.next().is_none(), "conversion left named cache files");
        pool.close().await;
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    admin.close().await;
    result
}

#[path = "../src/device_poll.rs"]
mod device_poll;

async fn issue_command_test(
    pool: &PgPool,
    user: uuid::Uuid,
    session: &str,
    id: uuid::Uuid,
    input: &serde_json::Value,
) -> std::result::Result<serde_json::Value, mint_native_api::device_commands::CommandError> {
    use mint_native_api::device_commands::{issue_in, CommandError};
    let mut tx = pool.begin().await.map_err(|_| CommandError::Unavailable)?;
    match issue_in(&mut tx, user, session, id, input).await {
        Ok(result) => {
            tx.commit().await.map_err(|_| CommandError::Unavailable)?;
            Ok(result)
        }
        Err(error) => {
            tx.rollback().await.map_err(|_| CommandError::Unavailable)?;
            Err(error)
        }
    }
}

async fn complete_delivered_fixture(pool: &PgPool, command: &serde_json::Value) -> Result<()> {
    let id = uuid::Uuid::parse_str(command["id"].as_str().context("missing command id")?)?;
    let result = sqlx::query(
        "UPDATE device_commands SET status='succeeded' WHERE id=$1 AND status='delivered'",
    )
    .bind(id)
    .execute(pool)
    .await?;
    ensure!(
        result.rows_affected() == 1,
        "expected one delivered command"
    );
    Ok(())
}

async fn poll_core_test(
    pool: &PgPool,
    redis: &redis::Client,
    user: uuid::Uuid,
    session: &str,
    id: uuid::Uuid,
    input: &serde_json::Value,
) -> std::result::Result<serde_json::Value, device_poll::PollError> {
    let (receiver, heartbeat) = device_poll::heartbeat(input)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| device_poll::PollError::Unavailable)?;
    sqlx::query("SELECT id FROM users WHERE id=$1 AND status='active' FOR SHARE")
        .bind(user)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| device_poll::PollError::Unavailable)?;
    sqlx::query("SELECT id FROM sessions WHERE id=$1 AND expires_at>clock_timestamp() FOR SHARE")
        .bind(session)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| device_poll::PollError::Unavailable)?;
    let result =
        device_poll::poll_in(&mut tx, redis, user, session, id, &receiver, Some(heartbeat)).await;
    if result.is_ok() {
        tx.commit()
            .await
            .map_err(|_| device_poll::PollError::Unavailable)?;
    } else {
        tx.rollback()
            .await
            .map_err(|_| device_poll::PollError::Unavailable)?;
    }
    result
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn device_command_core_contract() -> Result<()> {
    use futures_util::future::join_all;
    use mint_native_api::device_commands::CommandError;

    let mut url = database_url(&std::env::var("API_TEST_DATABASE_URL")?)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_api_commands_core_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        url.set_path(&db);
        let pool = PgPoolOptions::new().max_connections(16).connect(url.as_str()).await?;
        migrate(&pool).await?;
        let user = uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000001")?;
        let other = uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000002")?;
        let id = uuid::Uuid::parse_str("11111111-1111-4111-8111-111111111111")?;
        let ready_id = uuid::Uuid::parse_str("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")?;
        let analyzing_id = uuid::Uuid::parse_str("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb")?;
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'command-core-a@example.invalid','A','x','active'),($2,'command-core-b@example.invalid','B','x','active')").bind(user).bind(other).execute(&pool).await?;
        for (u,s,expires) in [(user,"receiver",true),(user,"controller",true),(user,"expired",false),(other,"foreign",true)] {
            sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,clock_timestamp()+$3 * interval '1 hour')").bind(s).bind(u).bind(if expires { 1_i32 } else { -1_i32 }).execute(&pool).await?;
        }
        let state = serde_json::json!({"playing":false,"time":0,"duration":60,"volume":50,"trackId":null,"queue":[],"currentIndex":0,"shuffle":false,"repeat":0});
        sqlx::query("INSERT INTO connected_devices(id,user_id,auth_session_id,token_hash,name,kind,state) VALUES($1,$2,'receiver','hash','receiver','native',$3)")
            .bind(id).bind(user).bind(sqlx::types::Json(&state)).execute(&pool).await?;
        sqlx::query("INSERT INTO tracks(id,title,artist,album,stage,file_path,existing_file_path) VALUES($1,'Ready','Artist','Album','ready','/ready',NULL),($2,'Analyzing','Artist','Album','analyzing',NULL,'/analyzing')")
            .bind(ready_id).bind(analyzing_id).execute(&pool).await?;
        let play = serde_json::json!({"action":"play","ignored":true});
        ensure!(matches!(issue_command_test(&pool,other,"foreign",id,&play).await,Err(CommandError::DeviceNotFound)));
        ensure!(matches!(issue_command_test(&pool,user,"expired",id,&play).await,Err(CommandError::Unauthorized)));
        ensure!(matches!(issue_command_test(&pool,user,"controller",id,&serde_json::json!({"action":"seek","value":-1})).await,Err(CommandError::Invalid)));
        let handoff = serde_json::json!({"action":"handoff","handoff":{"queue":[ready_id],"currentIndex":0,"position":0,"playing":true,"shuffle":false,"repeat":0}});
        ensure!(matches!(issue_command_test(&pool,user,"controller",id,&handoff).await,Err(CommandError::HandoffUnsupported)));
        sqlx::query("UPDATE connected_devices SET revoked_at=now() WHERE id=$1").bind(id).execute(&pool).await?;
        ensure!(matches!(issue_command_test(&pool,user,"controller",id,&play).await,Err(CommandError::DeviceNotFound)));
        sqlx::query("UPDATE connected_devices SET revoked_at=NULL,last_seen_at=now()-interval '26 seconds' WHERE id=$1").bind(id).execute(&pool).await?;
        ensure!(matches!(issue_command_test(&pool,user,"controller",id,&play).await,Err(CommandError::Asleep)));
        sqlx::query("UPDATE connected_devices SET last_seen_at=now() WHERE id=$1").bind(id).execute(&pool).await?;
        sqlx::query("UPDATE sessions SET expires_at=now()-interval '1 second' WHERE id='receiver'").execute(&pool).await?;
        ensure!(matches!(issue_command_test(&pool,user,"controller",id,&play).await,Err(CommandError::ReceiverSessionExpired)));
        sqlx::query("UPDATE connected_devices SET kind='web',last_seen_at=now()-interval '26 seconds' WHERE id=$1").bind(id).execute(&pool).await?;
        ensure!(matches!(issue_command_test(&pool,user,"controller",id,&play).await,Err(CommandError::WebSessionExpired)));
        sqlx::query("UPDATE sessions SET expires_at=now()+interval '1 hour' WHERE id='receiver'").execute(&pool).await?;
        ensure!(matches!(issue_command_test(&pool,user,"controller",id,&play).await,Err(CommandError::Asleep)));
        sqlx::query("UPDATE connected_devices SET kind='native',last_seen_at=now() WHERE id=$1").bind(id).execute(&pool).await?;
        // A caller abandoning its transaction cannot leave an issued command behind.
        let mut abandoned = pool.begin().await?;
        let abandoned_command = mint_native_api::device_commands::issue_in(&mut abandoned,user,"controller",id,&play).await.map_err(|e| anyhow::anyhow!("issue before cancellation: {e:?}"))?;
        let abandoned_id = uuid::Uuid::parse_str(abandoned_command["id"].as_str().context("missing abandoned command id")?)?;
        drop(abandoned);
        let mut check = pool.begin().await?;
        let sequence: i32 = timeout(Duration::from_secs(5),sqlx::query_scalar("SELECT sequence FROM connected_devices WHERE id=$1 FOR UPDATE").bind(id).fetch_one(&mut *check)).await??;
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM device_commands WHERE id=$1)").bind(abandoned_id).fetch_one(&mut *check).await?;
        ensure!(sequence == 0 && !exists);
        check.rollback().await?;
        let unavailable = serde_json::json!({"action":"queue","trackIds":["cccccccc-cccc-4ccc-8ccc-cccccccccccc"],"currentIndex":0});
        ensure!(matches!(issue_command_test(&pool,user,"controller",id,&unavailable).await,Err(CommandError::NotPlayable)));
        let case_duplicate = serde_json::json!({"action":"queue","trackIds":[ready_id.to_string(),ready_id.to_string().to_uppercase()],"currentIndex":0});
        ensure!(matches!(issue_command_test(&pool,user,"controller",id,&case_duplicate).await,Err(CommandError::NotPlayable)));
        let queue = serde_json::json!({"action":"queue","trackIds":[ready_id,ready_id,analyzing_id],"currentIndex":1,"ignored":true});
        let issued = issue_command_test(&pool,user,"controller",id,&queue).await.map_err(|e| anyhow::anyhow!("issue queue: {e:?}"))?;
        ensure!(issued["sequence"] == 1 && issued["status"] == "pending" && issued["command"].get("ignored").is_none());
        sqlx::query("UPDATE device_commands SET status='succeeded' WHERE id=$1").bind(uuid::Uuid::parse_str(issued["id"].as_str().context("missing command id")?)?).execute(&pool).await?;
        let calls = (0..8).map(|_| issue_command_test(&pool,user,"controller",id,&play));
        let mut sequences = join_all(calls).await.into_iter().map(|result| {
            let command = result.map_err(|error| anyhow::anyhow!("concurrent issue: {error:?}"))?;
            command["sequence"].as_i64().context("missing command sequence")
        }).collect::<Result<Vec<_>>>()?;
        sequences.sort_unstable();
        ensure!(sequences == (2..=9).collect::<Vec<_>>());
        ensure!(matches!(issue_command_test(&pool,user,"controller",id,&play).await,Err(CommandError::Busy)));
        sqlx::query("UPDATE device_commands SET expires_at=now()-interval '1 second' WHERE device_id=$1 AND status='pending'").bind(id).execute(&pool).await?;
        let issued = issue_command_test(&pool,user,"controller",id,&play).await.map_err(|e| anyhow::anyhow!("issue after expiry: {e:?}"))?;
        ensure!(issued["sequence"] == 10 && issued["command"] == serde_json::json!({"action":"play"}));
        // Deleting an acting session before the shared user/session guard wins.
        let mut guard = pool.begin().await?;
        sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE").bind(user).fetch_one(&mut *guard).await?;
        let call_pool = pool.clone(); let call_play = play.clone();
        let call = tokio::spawn(async move { issue_command_test(&call_pool,user,"controller",id,&call_play).await });
        wait_for_guard_user_lock(&pool).await?;
        sqlx::query("DELETE FROM sessions WHERE id='controller'").execute(&mut *guard).await?;
        guard.commit().await?;
        ensure!(matches!(call.await?,Err(CommandError::Unauthorized)));
        let sequence: i32 = sqlx::query_scalar("SELECT sequence FROM connected_devices WHERE id=$1").bind(id).fetch_one(&pool).await?;
        ensure!(sequence == 10);
        pool.close().await;
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    admin.close().await;
    result
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL and task-owned Redis"]
async fn device_poll_core_contract() -> Result<()> {
    use futures_util::StreamExt;
    let mut url = database_url(&std::env::var("API_TEST_DATABASE_URL")?)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_api_poll_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        url.set_path(&db);
        let pool = PgPoolOptions::new().max_connections(8).connect(url.as_str()).await?;
        migrate(&pool).await?;
        let user = uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000001")?;
        let disabled = uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000002")?;
        let track = "11111111-1111-4111-8111-111111111111";
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'poll-a@example.invalid','A','x','active'),($2,'poll-b@example.invalid','B','x','disabled')").bind(user).bind(disabled).execute(&pool).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES('receiver',$1,now()+interval '1 hour','native:receiver'),('other-session',$1,now()+interval '1 hour','controller'),('expired',$1,now()-interval '1 hour','controller'),('disabled',$2,now()+interval '1 hour','controller')").bind(user).bind(disabled).execute(&pool).await?;
        let receiver = "receiver-token-0123456789-abcdefghijk";
        let state = serde_json::json!({"playing":false,"time":0,"duration":60,"volume":50,"trackId":track,"currentIndex":0,"shuffle":false,"repeat":0,"queue":[track]});
        let id: uuid::Uuid = sqlx::query_scalar("INSERT INTO connected_devices(user_id,auth_session_id,kind,token_hash,name,state) VALUES($1,'receiver','native',$2,'Phone',$3) RETURNING id").bind(user).bind(hex::encode(Sha256::digest(receiver.as_bytes()))).bind(sqlx::types::Json(&state)).fetch_one(&pool).await?;
        sqlx::query("INSERT INTO device_commands(device_id,actor_id,actor_session_id,sequence,command,status,expires_at,created_at) VALUES
            ($1,$2,'receiver',1,'{\"action\":\"play\"}','pending',now()+interval '1 hour',now()-interval '25 hours'),
            ($1,$2,'receiver',2,'{\"action\":\"play\"}','pending',now()-interval '1 hour',now()),
            ($1,$2,'receiver',3,'{\"action\":\"play\"}','delivered',now()-interval '1 hour',now()),
            ($1,$2,'expired',4,'{\"action\":\"pause\"}','pending',now()+interval '1 hour',now()),
            ($1,$3,'disabled',5,'{\"action\":\"next\"}','pending',now()+interval '1 hour',now()),
            ($1,$2,'receiver',6,'{\"action\":\"play\"}','pending',now()+interval '1 hour',now()),
            ($1,$2,'receiver',7,'{\"action\":\"next\"}','pending',now()+interval '1 hour',now())").bind(id).bind(user).bind(disabled).execute(&pool).await?;
        let rp = port()?;
        let redis_process = Process(Command::new(std::env::var("API_TEST_REDIS_SERVER")?).args(["--bind","127.0.0.1","--port",&rp.to_string(),"--save","","--appendonly","no"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(rp).await?;
        let redis = redis::Client::open(format!("redis://127.0.0.1:{rp}/"))?;
        let mut subscriber = redis.get_async_pubsub().await?;
        subscriber.subscribe(format!("mint:user:{user}")).await?;
        sqlx::query("UPDATE connected_devices SET sequence=7 WHERE id=$1").bind(id).execute(&pool).await?;
        let issued = issue_command_test(&pool,user,"receiver",id,&serde_json::json!({"action":"play"}))
            .await.map_err(|error| anyhow::anyhow!("issue command: {error:?}"))?;
        ensure!(issued["sequence"] == 8);
        let mut partial = state.clone(); partial.as_object_mut().context("state")?.remove("queue"); partial["playing"] = serde_json::json!(true); partial["time"] = serde_json::json!(12);
        let heartbeat = serde_json::json!({"token":receiver,"state":partial});
        let first = poll_core_test(&pool,&redis,user,"receiver",id,&heartbeat).await.map_err(|e| anyhow::anyhow!("poll: {e:?}"))?;
        ensure!(first["command"].is_null());
        let msg = timeout(Duration::from_secs(2),subscriber.on_message().next()).await?.context("no playback event")?;
        let event: serde_json::Value = serde_json::from_str(&msg.get_payload::<String>()?)?;
        ensure!(event["type"] == "playback" && event["data"]["deviceId"] == id.to_string() && event["data"]["deviceName"] == "Phone" && event["data"]["playing"] == true && event["data"]["time"] == 12 && event["data"]["trackId"] == track && event["data"]["scrubbing"] == false && event["data"].get("reportedAt").and_then(serde_json::Value::as_str).is_some());
        let stored: serde_json::Value = sqlx::query_scalar::<_,sqlx::types::Json<serde_json::Value>>("SELECT state FROM connected_devices WHERE id=$1").bind(id).fetch_one(&pool).await?.0;
        ensure!(stored["queue"] == serde_json::json!([track]) && stored["playing"] == true);
        let statuses: Vec<(i32,String,Option<String>)> = sqlx::query_as("SELECT sequence,status,error FROM device_commands WHERE device_id=$1 ORDER BY sequence").bind(id).fetch_all(&pool).await?;
        ensure!(statuses.len() == 7 && statuses[0].0 == 2 && statuses[0].1 == "expired" && statuses[1].1 == "expired" && statuses[2] == (4,"failed".into(),Some("Controller session expired.".into())));
        let second = poll_core_test(&pool,&redis,user,"receiver",id,&heartbeat).await.map_err(|e| anyhow::anyhow!("poll: {e:?}"))?;
        ensure!(second["command"].is_null());
        let disabled_status: String = sqlx::query_scalar("SELECT status FROM device_commands WHERE device_id=$1 AND sequence=5").bind(id).fetch_one(&pool).await?;
        ensure!(disabled_status == "failed");
        let (a,b) = tokio::join!(poll_core_test(&pool,&redis,user,"receiver",id,&heartbeat),poll_core_test(&pool,&redis,user,"receiver",id,&heartbeat));
        let (a,b) = (a.map_err(|e| anyhow::anyhow!("poll: {e:?}"))?,b.map_err(|e| anyhow::anyhow!("poll: {e:?}"))?);
        let command = if a["command"].is_null() { &b["command"] } else { ensure!(b["command"].is_null()); &a["command"] };
        ensure!(command["sequence"] == 6 && command["status"] == "delivered" && command["command"]["action"] == "play");
        complete_delivered_fixture(&pool,command).await?;
        let next = poll_core_test(&pool,&redis,user,"receiver",id,&heartbeat).await.map_err(|e| anyhow::anyhow!("poll: {e:?}"))?;
        ensure!(next["command"]["sequence"] == 7);
        complete_delivered_fixture(&pool,&next["command"]).await?;
        let next = poll_core_test(&pool,&redis,user,"receiver",id,&heartbeat).await.map_err(|e| anyhow::anyhow!("poll: {e:?}"))?;
        ensure!(next["command"]["sequence"] == 8 && next["command"]["id"] == issued["id"]);
        complete_delivered_fixture(&pool,&next["command"]).await?;
        let wrong = serde_json::json!({"token":"x".repeat(43),"state":partial});
        ensure!(matches!(poll_core_test(&pool,&redis,user,"receiver",id,&wrong).await,Err(device_poll::PollError::Forbidden)));
        ensure!(matches!(poll_core_test(&pool,&redis,user,"other-session",id,&heartbeat).await,Err(device_poll::PollError::Forbidden)));
        sqlx::query("UPDATE connected_devices SET revoked_at=now() WHERE id=$1").bind(id).execute(&pool).await?;
        ensure!(matches!(poll_core_test(&pool,&redis,user,"receiver",id,&heartbeat).await,Err(device_poll::PollError::NotFound)));
        sqlx::query("UPDATE connected_devices SET revoked_at=NULL WHERE id=$1").bind(id).execute(&pool).await?;
        let mut invalid = heartbeat.clone(); invalid["state"]["trackId"] = serde_json::Value::Null;
        ensure!(matches!(poll_core_test(&pool,&redis,user,"receiver",id,&invalid).await,Err(device_poll::PollError::Invalid)));
        let mut invalid = heartbeat.clone(); invalid["state"]["queue"] = serde_json::Value::Null;
        ensure!(matches!(device_poll::heartbeat(&invalid),Err(device_poll::PollError::Invalid)));
        sqlx::query("INSERT INTO device_commands(device_id,actor_id,actor_session_id,sequence,command,status,expires_at) VALUES($1,$2,'receiver',9,'{\"action\":\"next\"}','pending',now()+interval '1 hour')").bind(id).bind(user).execute(&pool).await?;
        // A nonresponsive private TCP peer triggers the bounded publication deadline.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let dead_port = listener.local_addr()?.port();
        let peer = tokio::spawn(async move { let (socket,_) = listener.accept().await.expect("accept"); tokio::time::sleep(Duration::from_secs(10)).await; drop(socket); });
        let unresponsive = redis::Client::open(format!("redis://127.0.0.1:{dead_port}/"))?;
        let before: serde_json::Value = sqlx::query_scalar::<_,sqlx::types::Json<serde_json::Value>>("SELECT state FROM connected_devices WHERE id=$1").bind(id).fetch_one(&pool).await?.0;
        let mut changed = heartbeat.clone(); changed["state"]["time"] = serde_json::json!(42);
        let started = tokio::time::Instant::now();
        ensure!(matches!(poll_core_test(&pool,&unresponsive,user,"receiver",id,&changed).await,Err(device_poll::PollError::Unavailable)));
        ensure!(started.elapsed() >= Duration::from_millis(400) && started.elapsed() < Duration::from_secs(5));
        peer.abort();
        let after: serde_json::Value = sqlx::query_scalar::<_,sqlx::types::Json<serde_json::Value>>("SELECT state FROM connected_devices WHERE id=$1").bind(id).fetch_one(&pool).await?.0;
        let status: String = sqlx::query_scalar("SELECT status FROM device_commands WHERE device_id=$1 AND sequence=9").bind(id).fetch_one(&pool).await?;
        ensure!(before == after && status == "pending");
        let retry = poll_core_test(&pool,&redis,user,"receiver",id,&changed).await.map_err(|e| anyhow::anyhow!("retry: {e:?}"))?;
        ensure!(retry["command"]["sequence"] == 9);
        sqlx::query("UPDATE device_commands SET status='succeeded' WHERE device_id=$1 AND sequence=9").bind(id).execute(&pool).await?;
        sqlx::query("INSERT INTO device_commands(device_id,actor_id,actor_session_id,sequence,command,status,expires_at) VALUES($1,$2,'receiver',10,'{\"action\":\"next\"}','pending',now()+interval '1 hour')").bind(id).bind(user).execute(&pool).await?;
        // Model the existing detached mutation worker: cancel the client-facing
        // task while the worker holds its transaction during publication.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let dead_port = listener.local_addr()?.port();
        let (accepted, ready_signal) = tokio::sync::oneshot::channel();
        let peer = tokio::spawn(async move { let (socket,_) = listener.accept().await.expect("accept"); let _ = accepted.send(()); tokio::time::sleep(Duration::from_secs(10)).await; drop(socket); });
        let unresponsive = redis::Client::open(format!("redis://127.0.0.1:{dead_port}/"))?;
        let (finished, result_signal) = tokio::sync::oneshot::channel();
        let worker_pool = pool.clone(); let worker_input = changed.clone();
        let client = tokio::spawn(async move {
            let worker = tokio::spawn(async move {
                let result = poll_core_test(&worker_pool,&unresponsive,user,"receiver",id,&worker_input).await;
                let _ = finished.send(result);
            });
            let _ = worker.await;
        });
        timeout(Duration::from_secs(5),ready_signal).await??;
        client.abort();
        let mut probe = pool.begin().await?;
        let locked = sqlx::query("SELECT id FROM connected_devices WHERE id=$1 FOR UPDATE NOWAIT").bind(id).fetch_one(&mut *probe).await;
        ensure!(matches!(locked,Err(sqlx::Error::Database(ref e)) if e.code().as_deref()==Some("55P03")));
        probe.rollback().await?;
        ensure!(matches!(timeout(Duration::from_secs(5),result_signal).await??,Err(device_poll::PollError::Unavailable)));
        peer.abort();
        let status: String = sqlx::query_scalar("SELECT status FROM device_commands WHERE device_id=$1 AND sequence=10").bind(id).fetch_one(&pool).await?;
        ensure!(status == "pending");
        let retry = poll_core_test(&pool,&redis,user,"receiver",id,&changed).await.map_err(|e| anyhow::anyhow!("retry: {e:?}"))?;
        ensure!(retry["command"]["sequence"] == 10);
        sqlx::query("UPDATE device_commands SET status='succeeded' WHERE device_id=$1 AND sequence=10").bind(id).execute(&pool).await?;
        sqlx::query("INSERT INTO device_commands(device_id,actor_id,actor_session_id,sequence,command,status,expires_at) VALUES($1,$2,'receiver',11,'{\"action\":\"next\"}','pending',now()+interval '1 hour')").bind(id).bind(user).execute(&pool).await?;
        drop(subscriber); drop(redis_process);
        changed["state"]["time"] = serde_json::json!(43);
        ensure!(matches!(poll_core_test(&pool,&redis,user,"receiver",id,&changed).await,Err(device_poll::PollError::Unavailable)));
        let status: String = sqlx::query_scalar("SELECT status FROM device_commands WHERE device_id=$1 AND sequence=11").bind(id).fetch_one(&pool).await?;
        let saved: serde_json::Value = sqlx::query_scalar::<_,sqlx::types::Json<serde_json::Value>>("SELECT state FROM connected_devices WHERE id=$1").bind(id).fetch_one(&pool).await?.0;
        ensure!(status == "pending" && saved["time"] == 42);
        pool.close().await;
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    admin.close().await;
    result
}
