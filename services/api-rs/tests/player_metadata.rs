use anyhow::{ensure, Context, Result};
use argon2::{
    password_hash::{PasswordHasher, SaltString},
    Argon2,
};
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
) -> Result<(u16, String, serde_json::Value)> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    let wire = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}", body.len());
    socket.write_all(wire.as_bytes()).await?;
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(15), socket.read_to_end(&mut bytes)).await??;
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
    // Pages that do not exist answer in plain text.
    let body = serde_json::from_slice(&bytes[split + 4..]).unwrap_or_default();
    Ok((status, head, body))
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

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL and task-owned Redis and media binaries"]
async fn metadata_process_contract() -> Result<()> {
    let mut url = database_url(&std::env::var("API_TEST_DATABASE_URL")?)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_metadata_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        url.set_path(&db);
        let pool = PgPoolOptions::new().max_connections(5).connect(url.as_str()).await?;
        migrate(&pool).await?;
        let salt = SaltString::encode_b64(b"metadata-fixture").map_err(|_| anyhow::anyhow!("invalid fixture salt"))?;
        let hash = Argon2::default().hash_password(b"correct password", &salt)
            .map_err(|_| anyhow::anyhow!("fixture password hashing failed"))?.to_string();
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES
          ('00000000-0000-4000-8000-000000000001','user@example.com','Test',$1,'active','admin'),
          ('00000000-0000-4000-8000-000000000011','other@example.com','Other',$1,'active','user')")
            .bind(&hash).execute(&pool).await?;
        let fixture = Fixture(std::env::current_dir()?.join(format!("metadata-fixture-{}-{nonce}", std::process::id())));
        std::fs::create_dir(&fixture.0)?;
        let path = fixture.0.join("track.mp3").to_string_lossy().to_string();
        sqlx::query("INSERT INTO tracks(id,title,artist,album,duration_sec,existing_library_key,existing_file_path,stage) VALUES
          ('00000000-0000-4000-8000-000000000002','Title','Artist','Album',12,'mint-fs:track.mp3',$1,'ready'),
          ('00000000-0000-4000-8000-000000000003','Bad','Artist',NULL,NULL,'mint-fs:../outside.mp3',$1,'ready'),
          ('00000000-0000-4000-8000-000000000004','Queued','Artist',NULL,NULL,'mint-fs:track2.mp3',$1,'queued')")
            .bind(path).execute(&pool).await?;
        let (rp, mp, ap) = (port()?, port()?, port()?);
        let _redis = Process(Command::new(std::env::var("API_TEST_REDIS_SERVER")?).args(["--bind","127.0.0.1","--port",&rp.to_string(),"--save","","--appendonly","no"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let _media = Process(Command::new(std::env::var("API_TEST_MEDIA")?).env("MUSIC_DIR",&fixture.0).env("MEDIA_GRPC_LISTEN",format!("127.0.0.1:{mp}")).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(rp).await?; ready(mp).await?;
        let _api = Process(Command::new(env!("CARGO_BIN_EXE_mint-native-api")).env("DATABASE_URL",url.as_str()).env("REDIS_URL",format!("redis://127.0.0.1:{rp}/")).env("MEDIA_GRPC_URL",format!("http://127.0.0.1:{mp}")).env("EXISTING_MUSIC_DIR",&fixture.0).env("MINT_API_BROWSER_AUDIO","true").env("PUBLIC_URL","https://allowed.example").env("LISTEN",format!("127.0.0.1:{ap}")).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(ap).await?;
        for (token, user) in [("metadata-admin", "00000000-0000-4000-8000-000000000001"), ("metadata-user", "00000000-0000-4000-8000-000000000011")] {
            sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2::uuid,now()+interval '1 hour')")
                .bind(hex::encode(Sha256::digest(token))).bind(user).execute(&pool).await?;
        }
        let auth = "Cookie: mint_session=metadata-admin\r\n";
        let other = "Cookie: mint_session=metadata-user\r\n";
        let info = "/api/player/info/00000000-0000-4000-8000-000000000002";
        let lyrics = "/api/player/lyrics/00000000-0000-4000-8000-000000000002";
        let session = "/api/player/session";
        for path in [info, lyrics, session] {
            let r = request(ap,"GET",path,"","").await?;
            ensure!(r.0 == 401 && r.1.to_ascii_lowercase().contains("cache-control: private, no-store"));
        }
        let s = request(ap,"GET",session,auth,"").await?;
        ensure!(s.0 == 200 && s.2 == serde_json::json!({"memberId":"00000000-0000-4000-8000-000000000001"}));
        let r = request(ap,"GET",info,auth,"").await?;
        ensure!(r.0 == 200 && r.1.to_ascii_lowercase().contains("cache-control: private, no-store") && r.2["track"]["title"] == "Title" && r.2["track"]["duration"] == 12 && r.2["track"]["existingDuration"].is_null() && r.2["track"]["createdAt"].as_str().is_some_and(|s| s.ends_with('Z')) && !r.2.to_string().contains("track.mp3"), "bad info");
        ensure!(request(ap,"GET","/api/player/info/not-a-uuid",auth,"").await?.0 == 400);
        for id in ["00000000-0000-4000-8000-000000000003","00000000-0000-4000-8000-000000000004"] {
            for kind in ["info","lyrics"] {
                ensure!(request(ap,"GET",&format!("/api/player/{kind}/{id}"),auth,"").await?.0 == 404);
            }
        }
        let missing = request(ap,"GET",lyrics,auth,"").await?;
        ensure!(missing.0 == 200 && missing.2["lyrics"].is_null() && missing.2["offsetMs"] == 0 && missing.2["admin"] == true && missing.2["warnings"].as_array().is_some_and(|a| !a.is_empty()));
        sqlx::raw_sql(r#"INSERT INTO lyric_matches(user_id,track_id,lyrics,offset_ms) VALUES
          ('00000000-0000-4000-8000-000000000001','00000000-0000-4000-8000-000000000002','{"instrumental":false,"plainLyrics":"saved","syncedLyrics":null}',-500),
          ('00000000-0000-4000-8000-000000000011','00000000-0000-4000-8000-000000000002',NULL,700)"#).execute(&pool).await?;
        let saved = request(ap,"GET",lyrics,auth,"").await?;
        ensure!(saved.0 == 200 && saved.2["lyrics"]["plainLyrics"] == "saved" && saved.2["offsetMs"] == -500 && saved.2["corrected"] == true && saved.2["admin"] == true);
        let isolated = request(ap,"GET",lyrics,other,"").await?;
        ensure!(isolated.0 == 200 && isolated.2["lyrics"].is_null() && isolated.2["offsetMs"] == 700 && isolated.2["admin"] == false);
        sqlx::query("UPDATE tracks SET file_path='/outside/different.mp3' WHERE id='00000000-0000-4000-8000-000000000002'").execute(&pool).await?;
        ensure!(request(ap,"GET",info,auth,"").await?.0 == 404);
        ensure!(request(ap,"GET",lyrics,auth,"").await?.0 == 404);
        sqlx::query("UPDATE tracks SET file_path=NULL WHERE id='00000000-0000-4000-8000-000000000002'").execute(&pool).await?;
        sqlx::query("UPDATE lyric_matches SET lyrics=to_jsonb(repeat('x', 1048577)) WHERE user_id='00000000-0000-4000-8000-000000000001'").execute(&pool).await?;
        ensure!(request(ap,"GET",lyrics,auth,"").await?.0 == 503, "oversized lyrics not rejected");
        sqlx::query("ALTER TABLE lyric_matches RENAME TO lyric_matches_hidden").execute(&pool).await?;
        let failed = request(ap,"GET",lyrics,auth,"").await?;
        ensure!(failed.0 == 503 && !failed.2.to_string().contains("lyric_matches"), "database failure leaked details");
        sqlx::query("ALTER TABLE lyric_matches_hidden RENAME TO lyric_matches").execute(&pool).await?;
        for _ in 0..29 { let _ = request(ap,"GET",lyrics,other,"").await?; }
        let limited = request(ap,"GET",lyrics,other,"").await?;
        ensure!(limited.0 == 429 && limited.1.to_ascii_lowercase().contains("retry-after: 60"));
        let mut lock = pool.begin().await?;
        sqlx::query("LOCK TABLE tracks IN ACCESS EXCLUSIVE MODE").execute(&mut *lock).await?;
        let pending = tokio::spawn(async move { request(ap,"GET",info,auth,"").await });
        sleep(Duration::from_millis(300)).await;
        ensure!(!pending.is_finished(), "metadata read did not block");
        sqlx::query("UPDATE users SET status='disabled' WHERE id='00000000-0000-4000-8000-000000000001'").execute(&pool).await?;
        let revoked = pending.await??;
        ensure!(revoked.0 == 401, "revocation did not cancel blocked read");
        lock.rollback().await?;
        for path in [info, lyrics, session] {
            ensure!(request(ap,"GET",path,auth,"").await?.0 == 401);
        }
        pool.close().await;
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    result
}
