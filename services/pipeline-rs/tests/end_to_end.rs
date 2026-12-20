use anyhow::{bail, Context, Result};
use mint_pipeline_index::proto::{
    media_server::{Media, MediaServer},
    AudioMetadata, HealthRequest, HealthResponse, LibraryEntry, ReadArtworkRequest,
    ReadArtworkResponse, ReadFileRequest, ReadFileResponse, ReadMp3Request, ScanLibraryRequest,
};
use serde_json::Value;
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    Row,
};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    str::FromStr,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tonic::{Request, Response, Status};

struct PartialScanner {
    size: u64,
    ids: Vec<String>,
    fail: bool,
    stall: bool,
}
#[tonic::async_trait]
impl Media for PartialScanner {
    type ScanLibraryStream = tokio_stream::wrappers::ReceiverStream<Result<LibraryEntry, Status>>;
    type ReadFileStream = tokio_stream::wrappers::ReceiverStream<Result<ReadFileResponse, Status>>;
    type ReadMp3Stream = tokio_stream::wrappers::ReceiverStream<Result<ReadFileResponse, Status>>;
    async fn scan_library(
        &self,
        _: Request<ScanLibraryRequest>,
    ) -> Result<Response<Self::ScanLibraryStream>, Status> {
        let (sender, receiver) = tokio::sync::mpsc::channel(16);
        let size = self.size;
        let ids = self.ids.clone();
        let fail = self.fail;
        let stall = self.stall;
        tokio::spawn(async move {
            for id in ids {
                let entry = LibraryEntry {
                    id,
                    is_directory: false,
                    size_bytes: size,
                    metadata: Some(AudioMetadata {
                        title: "Partial scan".into(),
                        artist: "Fixture Artist".into(),
                        album: "".into(),
                        track: "".into(),
                        disc: "".into(),
                        year: "".into(),
                    }),
                    duration_ms: None,
                    codec: None,
                };
                if sender.send(Ok(entry)).await.is_err() {
                    return;
                }
            }
            if fail {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let _ = sender
                    .send(Err(Status::unavailable("fixture failure")))
                    .await;
            }
            if stall {
                std::future::pending::<()>().await;
                drop(sender);
            }
        });
        Ok(Response::new(tokio_stream::wrappers::ReceiverStream::new(
            receiver,
        )))
    }
    async fn read_file(
        &self,
        _: Request<ReadFileRequest>,
    ) -> Result<Response<Self::ReadFileStream>, Status> {
        Err(Status::unimplemented("fixture"))
    }
    async fn read_artwork(
        &self,
        _: Request<ReadArtworkRequest>,
    ) -> Result<Response<ReadArtworkResponse>, Status> {
        Err(Status::unimplemented("fixture"))
    }
    async fn read_mp3(
        &self,
        _: Request<ReadMp3Request>,
    ) -> Result<Response<Self::ReadMp3Stream>, Status> {
        Err(Status::unimplemented("fixture"))
    }
    async fn health(&self, _: Request<HealthRequest>) -> Result<Response<HealthResponse>, Status> {
        Err(Status::unimplemented("fixture"))
    }
}

struct Fixture {
    dir: PathBuf,
    child: Option<Child>,
}
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn redis_fixture(
    fail_progress: bool,
) -> Result<(String, Arc<Mutex<Vec<Value>>>, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let states = Arc::new(Mutex::new(Vec::new()));
    let captured = states.clone();
    let owner = Arc::new(Mutex::new(None::<String>));
    let task = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let captured = captured.clone();
            let owner = owner.clone();
            tokio::spawn(async move {
                let mut stream = BufReader::new(socket);
                let mut failed = false;
                loop {
                    let mut line = String::new();
                    if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
                        break;
                    }
                    let Ok(count) = line.trim().trim_start_matches('*').parse::<usize>() else {
                        break;
                    };
                    let mut args = Vec::new();
                    for _ in 0..count {
                        line.clear();
                        if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let Ok(len) = line.trim().trim_start_matches('$').parse::<usize>() else {
                            return;
                        };
                        let mut data = vec![0; len + 2];
                        if stream.read_exact(&mut data).await.is_err() {
                            return;
                        }
                        args.push(String::from_utf8_lossy(&data[..len]).to_string());
                    }
                    let reply = {
                        let mut owner = owner.lock().unwrap();
                        match args.first().map(String::as_str) {
                            Some("SET")
                                if args.get(1).map(String::as_str)
                                    == Some("mint:library-index:lock") =>
                            {
                                if owner.is_some() {
                                    "$-1\r\n".to_owned()
                                } else {
                                    *owner = Some(args[2].clone());
                                    "+OK\r\n".to_owned()
                                }
                            }
                            Some("GET") => match owner.as_ref() {
                                Some(token) => format!("${}\r\n{}\r\n", token.len(), token),
                                None => "$-1\r\n".to_owned(),
                            },
                            Some("EVAL") => {
                                let keys: usize = args[2].parse().unwrap();
                                let token = &args[3 + keys];
                                if owner.as_ref() != Some(token) {
                                    ":0\r\n".to_owned()
                                } else if keys >= 2 && args[4] == "mint:library-index" {
                                    if keys == 3 {
                                        captured
                                            .lock()
                                            .unwrap()
                                            .push(serde_json::json!({"deleted": "mint:stats"}));
                                    }
                                    let value: Value =
                                        serde_json::from_str(&args[4 + keys]).unwrap();
                                    let reject = fail_progress
                                        && !failed
                                        && value["state"] == "indexing"
                                        && value["indexed"] == 200;
                                    failed |= reject;
                                    captured.lock().unwrap().push(value);
                                    if reject {
                                        "-ERR fixture status failure\r\n".to_owned()
                                    } else {
                                        ":1\r\n".to_owned()
                                    }
                                } else {
                                    if args[1].contains("'del'") {
                                        *owner = None;
                                    }
                                    ":1\r\n".to_owned()
                                }
                            }
                            _ => "+OK\r\n".to_owned(),
                        }
                    };
                    if stream.get_mut().write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    Ok((format!("redis://{addr}/0"), states, task))
}

fn test_database_url(value: &str) -> Result<url::Url> {
    let (scheme, rest) = value
        .split_once("://")
        .context("invalid test database URL")?;
    if !matches!(scheme, "postgres" | "postgresql") {
        bail!("invalid test database URL");
    }
    let (authority, database) = rest.split_once('/').context("invalid test database URL")?;
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let valid_host = host_port == "127.0.0.1"
        || host_port.strip_prefix("127.0.0.1:").is_some_and(|port| {
            !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|port| port != 0)
        });
    if !valid_host || database != "mint_library_test" {
        bail!("test database URL must use numeric 127.0.0.1 and mint_library_test without URL options");
    }
    let mut url =
        url::Url::parse(value).map_err(|_| anyhow::anyhow!("invalid test database URL"))?;
    if url.host_str() != Some("127.0.0.1") || url.path() != "/mint_library_test" {
        bail!("invalid test database URL");
    }
    if url.port().is_none() {
        url.set_port(Some(5432))
            .map_err(|_| anyhow::anyhow!("invalid test database URL"))?;
    }
    // Avoid consulting pgpass when a password is omitted.
    if url.password().is_none() {
        url.set_password(Some(""))
            .map_err(|_| anyhow::anyhow!("invalid test database URL"))?;
    }
    Ok(url)
}

#[test]
fn test_database_url_restricts_host_database_and_overrides() {
    for input in [
        "postgres://user:fixture@127.0.0.1:5432/mint_library_test",
        "postgresql://127.0.0.1/mint_library_test",
        "postgres://user:p%40ss@127.0.0.1:55439/mint_library_test",
    ] {
        assert!(test_database_url(input).is_ok());
    }
    for input in [
        "postgres://localhost:5432/mint_library_test",
        "postgres://127.1/mint_library_test",
        "postgres://2130706433/mint_library_test",
        "postgres://[::1]/mint_library_test",
        "postgres://127.0.0.1/mint_library_test_other",
        "postgres://127.0.0.1/other/../mint_library_test",
        "postgres://127.0.0.1/mint_library_test?host=elsewhere",
        "postgres://127.0.0.1/mint_library_test?dbname=other",
        "postgres://127.0.0.1/mint_library_test#fragment",
        "postgres://127.0.0.1:0/mint_library_test",
    ] {
        assert!(test_database_url(input).is_err());
    }
}

#[test]
fn serve_rejects_bad_configuration_and_fails_closed() -> Result<()> {
    let binary = env!("CARGO_BIN_EXE_mint-pipeline-index");
    let run = |interval: Option<&str>, token: Option<&str>, redis: &str| {
        let mut command = Command::new(binary);
        command
            .arg("serve")
            .env_clear()
            .env("DATABASE_URL", "postgres://private-secret@127.0.0.1/test")
            .env("REDIS_URL", redis)
            .env("MEDIA_GRPC_URL", "http://127.0.0.1:1")
            .env("EXISTING_MUSIC_DIR", "/private-media-path");
        if let Some(value) = interval {
            command.env("MINT_PIPELINE_INDEX_INTERVAL_SECONDS", value);
        }
        if let Some(value) = token {
            command.env("MINT_PIPELINE_INDEX_LEASE_TOKEN", value);
        }
        command.output()
    };
    for (interval, token, code) in [
        (Some("0"), None, 2),
        (Some("21601"), None, 2),
        (None, Some("parent-token"), 2),
        (None, None, 1),
    ] {
        let output = run(interval, token, "redis://127.0.0.1:1")?;
        assert_eq!(output.status.code(), Some(code));
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(!text.contains("private-secret"));
        assert!(!text.contains("private-media-path"));
    }
    let output = Command::new(binary).arg("serve").env_clear().output()?;
    assert_eq!(output.status.code(), Some(2));
    Ok(())
}

#[tokio::test]
#[ignore = "requires task-owned PostgreSQL and a Rust media binary"]
async fn real_media_and_postgres() -> Result<()> {
    let configured_url =
        std::env::var("PIPELINE_TEST_DATABASE_URL").context("set PIPELINE_TEST_DATABASE_URL")?;
    let mut url = test_database_url(&configured_url)?;
    let media_binary =
        std::env::var("PIPELINE_TEST_MEDIA_BINARY").context("set PIPELINE_TEST_MEDIA_BINARY")?;
    let options = PgConnectOptions::from_str(url.as_str())
        .map_err(|_| anyhow::anyhow!("invalid test database URL"))?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .map_err(|_| anyhow::anyhow!("cannot connect to test database"))?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let name = format!("mint_idx_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{name}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect_with(options.database(&name))
            .await
            .map_err(|_| anyhow::anyhow!("cannot connect to cloned test database"))?;
        url.set_path(&name);
        let (redis, states, redis_task) = redis_fixture(false).await?;
        let run = tokio::spawn(run_test(
            pool.clone(),
            url.to_string(),
            redis,
            states,
            media_binary,
            nonce,
        ))
        .await;
        pool.close().await;
        redis_task.abort();
        run??;
        Ok(())
    }
    .await;
    let drop_result = sqlx::query(&format!("DROP DATABASE \"{name}\" WITH (FORCE)"))
        .execute(&admin)
        .await;
    admin.close().await;
    drop_result?;
    result
}

async fn run_test(
    pool: sqlx::PgPool,
    database: String,
    redis: String,
    states: Arc<Mutex<Vec<Value>>>,
    media_binary: String,
    nonce: u128,
) -> Result<()> {
    mint_bootstrap::migrate(&pool).await?;
    // All destructive SQL targets the newly cloned database only.
    sqlx::query("TRUNCATE tracks CASCADE")
        .execute(&pool)
        .await?;
    let dir = std::env::current_dir()?.join(format!(".integration-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let mut fixture = Fixture {
        dir: dir.clone(),
        child: None,
    };
    let root = dir.join("music");
    std::fs::create_dir_all(root.join("Artist/Album"))?;
    let sample = std::fs::read("../media-rs/tests/fixtures/fixture.mp3")?;
    for i in 0..205 {
        std::fs::write(root.join(format!("Artist/Album/{i:03}.mp3")), &sample)?;
    }
    let reserve = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = reserve.local_addr()?.port();
    drop(reserve);
    fixture.child = Some(
        Command::new(media_binary)
            .env("MUSIC_DIR", &root)
            .env("MEDIA_GRPC_LISTEN", format!("127.0.0.1:{port}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let endpoint = format!("http://127.0.0.1:{port}");
    for attempt in 0..100 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            break;
        }
        if attempt == 99 {
            bail!("Media subprocess did not start");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let legacy_path = root
        .join("Artist/Album/000.mp3")
        .to_str()
        .unwrap()
        .to_string();
    let legacy: String=sqlx::query_scalar("insert into tracks (title,artist,album,duration_sec,codec,bytes,file_path,existing_library_key,existing_file_path,existing_codec,stage) values ('Upgraded','Artist','Album',123,'flac',42,'/upgraded.flac','legacy:42',$1,'mp3','ready') returning id::text").bind(&legacy_path).fetch_one(&pool).await?;
    let user: String=sqlx::query_scalar("insert into users (email,name,password_hash) values ($1,'Fixture','fixture') returning id::text").bind(format!("pipeline-test-{nonce}@example.invalid")).fetch_one(&pool).await?;
    sqlx::query("insert into user_tracks (user_id,track_id) values ($1::uuid,$2::uuid)")
        .bind(&user)
        .bind(&legacy)
        .execute(&pool)
        .await?;
    assert_eq!(
        mint_pipeline_index::index(&database, &redis, &endpoint, &root).await?,
        205
    );
    let initial_states = states.lock().unwrap().clone();
    scheduler_process(&pool, &database, &redis, &endpoint, &root, &states).await?;
    if let Ok(redis_binary) = std::env::var("PIPELINE_TEST_REDIS_BINARY") {
        real_redis_takeover(&pool, &database, &endpoint, &root, &redis_binary).await?;
    }
    let count: i64 = sqlx::query_scalar("select count(*) from tracks")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 205);
    let row=sqlx::query("select existing_library_key,title,file_path,codec,bytes,existing_codec from tracks where id=$1::uuid").bind(&legacy).fetch_one(&pool).await?;
    assert_eq!(
        row.get::<String, _>("existing_library_key"),
        "mint-fs:Artist/Album/000.mp3"
    );
    assert_eq!(row.get::<String, _>("title"), "Upgraded");
    assert_eq!(row.get::<String, _>("file_path"), "/upgraded.flac");
    assert_eq!(row.get::<String, _>("codec"), "flac");
    assert_eq!(row.get::<i64, _>("bytes"), 42);
    assert_eq!(row.get::<String, _>("existing_codec"), "mp3");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from user_tracks where track_id=$1::uuid")
            .bind(&legacy)
            .fetch_one(&pool)
            .await?,
        1
    );
    let ordinary=sqlx::query("select title,artist,existing_codec,library_match_key,existing_duration_sec from tracks where existing_library_key='mint-fs:Artist/Album/001.mp3'").fetch_one(&pool).await?;
    assert_eq!(ordinary.get::<String, _>("title"), "Fixture Title");
    assert_eq!(ordinary.get::<String, _>("artist"), "Fixture Artist");
    assert_eq!(ordinary.get::<String, _>("existing_codec"), "mp3");
    assert_eq!(
        ordinary.get::<String, _>("library_match_key"),
        "fixture artist|fixture title"
    );
    assert!(ordinary
        .get::<Option<i32>, _>("existing_duration_sec")
        .is_some());
    let mut changed = sample.clone();
    let pos = changed
        .windows(b"Fixture Title".len())
        .position(|v| v == b"Fixture Title")
        .unwrap();
    changed[pos..pos + 13].copy_from_slice(b"Changed Title");
    std::fs::write(root.join("Artist/Album/001.mp3"), changed)?;
    std::fs::remove_file(root.join("Artist/Album/002.mp3"))?;
    assert_eq!(
        mint_pipeline_index::index(&database, &redis, &endpoint, &root).await?,
        204
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "select title from tracks where existing_library_key='mint-fs:Artist/Album/001.mp3'"
        )
        .fetch_one(&pool)
        .await?,
        "Changed Title"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from tracks")
            .fetch_one(&pool)
            .await?,
        205
    );
    let cli_database = database.clone();
    let cli_redis = redis.clone();
    let cli_endpoint = endpoint.clone();
    let cli_root = root.clone();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_mint-pipeline-index"))
            .arg("index")
            .env("DATABASE_URL", cli_database)
            .env("REDIS_URL", cli_redis)
            .env("MEDIA_GRPC_URL", cli_endpoint)
            .env("EXISTING_MUSIC_DIR", cli_root)
            .output()
    })
    .await??;
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("204 files indexed"));
    let missing = dir.join("wrong-root");
    std::fs::create_dir(&missing)?;
    assert!(
        mint_pipeline_index::index(&database, &redis, &endpoint, &missing)
            .await
            .is_err()
    );
    assert_eq!(states.lock().unwrap().last().unwrap()["state"], "error");
    let mut snapshots = initial_states;
    snapshots.extend(states.lock().unwrap().clone());
    assert!(snapshots
        .iter()
        .any(|v| v["state"] == "indexing" && v["indexed"] == 200));
    assert!(snapshots
        .iter()
        .any(|v| v["state"] == "ready" && v["indexed"] == 205));
    assert!(snapshots.iter().any(|v| v["deleted"] == "mint:stats"));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let partial_url = format!("http://{}", listener.local_addr()?);
    let sample_size = sample.len() as u64;
    let partial_server = tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(MediaServer::new(PartialScanner {
                size: sample_size,
                ids: (3..204)
                    .map(|i| format!("Artist/Album/{i:03}.mp3"))
                    .collect(),
                fail: true,
                stall: false,
            }))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener))
            .await
    });
    assert!(
        mint_pipeline_index::index(&database, &redis, &partial_url, &root)
            .await
            .is_err()
    );
    partial_server.abort();
    let last = states.lock().unwrap().last().unwrap().clone();
    assert_eq!(last["state"], "error");
    assert_eq!(last["indexed"], 200);
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "select title from tracks where existing_library_key='mint-fs:Artist/Album/003.mp3'"
        )
        .fetch_one(&pool)
        .await?,
        "Partial scan"
    );
    sqlx::raw_sql(
        "create function pipeline_test_slow_insert() returns trigger language plpgsql as $$ begin perform pg_sleep(35); return null; end $$; \
         create trigger pipeline_test_slow_insert before insert on tracks for each statement execute function pipeline_test_slow_insert();",
    )
    .execute(&pool).await?;
    let slow_scan = tokio::time::timeout(
        Duration::from_secs(38),
        mint_pipeline_index::index(&database, &redis, &endpoint, &root),
    )
    .await;
    sqlx::raw_sql("drop trigger pipeline_test_slow_insert on tracks; drop function pipeline_test_slow_insert()").execute(&pool).await?;
    assert!(slow_scan
        .context("statement wait was not bounded")?
        .is_err());
    let last = states.lock().unwrap().last().unwrap().clone();
    assert_eq!(last["state"], "error");
    assert_eq!(last["indexed"], 0);
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "select title from tracks where existing_library_key='mint-fs:Artist/Album/203.mp3'"
        )
        .fetch_one(&pool)
        .await?,
        "Fixture Title"
    );
    let mut held_lock = pool.begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('mint-fs-library-index', 783))")
        .execute(&mut *held_lock)
        .await?;
    let locked_scan = tokio::time::timeout(
        Duration::from_secs(8),
        mint_pipeline_index::index(&database, &redis, &endpoint, &root),
    )
    .await;
    held_lock.rollback().await?;
    assert!(locked_scan
        .context("advisory lock wait was not bounded")?
        .is_err());
    let last = states.lock().unwrap().last().unwrap().clone();
    assert_eq!(last["state"], "error");
    assert_eq!(last["indexed"], 0);
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "select title from tracks where existing_library_key='mint-fs:Artist/Album/003.mp3'"
        )
        .fetch_one(&pool)
        .await?,
        "Partial scan"
    );
    sqlx::query("update tracks set existing_library_key='legacy-atomic' where existing_library_key='mint-fs:Artist/Album/003.mp3'")
        .execute(&pool).await?;
    let duplicate_path = root
        .join("Artist/Album/004.mp3")
        .to_str()
        .unwrap()
        .to_string();
    sqlx::query("insert into tracks (title,artist,existing_library_key,existing_file_path) values ('Duplicate','Fixture','legacy-duplicate',$1)")
        .bind(duplicate_path).execute(&pool).await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let atomic_url = format!("http://{}", listener.local_addr()?);
    let atomic_server = tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(MediaServer::new(PartialScanner {
                size: sample_size,
                ids: vec!["Artist/Album/003.mp3".into(), "Artist/Album/004.mp3".into()],
                fail: false,
                stall: false,
            }))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener))
            .await
    });
    let atomic_result = mint_pipeline_index::index(&database, &redis, &atomic_url, &root).await;
    atomic_server.abort();
    assert!(atomic_result.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "select count(*) from tracks where existing_library_key='legacy-atomic'"
        )
        .fetch_one(&pool)
        .await?,
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "select count(*) from tracks where existing_library_key='mint-fs:Artist/Album/003.mp3'"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    sqlx::query("delete from tracks where existing_library_key='legacy-duplicate'")
        .execute(&pool)
        .await?;
    // A conflicting Mint key on a path must reject the entire batch.
    sqlx::query("update tracks set existing_library_key='mint-fs:conflict' where existing_library_key='mint-fs:Artist/Album/001.mp3'").execute(&pool).await?;
    assert!(
        mint_pipeline_index::index(&database, &redis, &endpoint, &root)
            .await
            .is_err()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from tracks")
            .fetch_one(&pool)
            .await?,
        205
    );
    sqlx::query("update tracks set existing_library_key='mint-fs:Artist/Album/001.mp3' where existing_library_key='mint-fs:conflict'").execute(&pool).await?;
    let (failing_redis, failed_states, failing_task) = redis_fixture(true).await?;
    let failed_run = mint_pipeline_index::index(&database, &failing_redis, &endpoint, &root).await;
    failing_task.abort();
    assert!(failed_run.is_err());
    let recorded = failed_states.lock().unwrap().clone();
    assert_eq!(recorded.last().unwrap()["state"], "error");
    assert_eq!(recorded.last().unwrap()["indexed"], 200);
    assert!(!recorded.iter().any(|value| value["state"] == "ready"));
    assert!(
        mint_pipeline_index::index(&database, "redis://127.0.0.1:1", &endpoint, &root)
            .await
            .is_err()
    );
    Ok(())
}

async fn scheduler_process(
    pool: &sqlx::PgPool,
    database: &str,
    redis: &str,
    endpoint: &str,
    root: &std::path::Path,
    states: &Arc<Mutex<Vec<Value>>>,
) -> Result<()> {
    states.lock().unwrap().clear();
    let mut connection = redis::Client::open(redis)?
        .get_multiplexed_async_connection()
        .await?;
    redis::cmd("SET")
        .arg("mint:library-index:lock")
        .arg("fixture-owner")
        .arg("PX")
        .arg(30000)
        .arg("NX")
        .query_async::<()>(&mut connection)
        .await?;
    let mut recurring = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_mint-pipeline-index"))
            .arg("serve")
            .env_clear()
            .env("DATABASE_URL", database)
            .env("REDIS_URL", redis)
            .env("MEDIA_GRPC_URL", endpoint)
            .env("EXISTING_MUSIC_DIR", root)
            .env("MINT_PIPELINE_INDEX_INTERVAL_SECONDS", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert!(recurring.0.try_wait()?.is_none());
    assert!(
        states.lock().unwrap().is_empty(),
        "contender changed status"
    );
    redis::cmd("EVAL")
        .arg("return redis.call('del', KEYS[1])")
        .arg(1)
        .arg("mint:library-index:lock")
        .arg("fixture-owner")
        .query_async::<i64>(&mut connection)
        .await?;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if states
                .lock()
                .unwrap()
                .iter()
                .filter(|v| v["state"] == "ready")
                .count()
                >= 2
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert_eq!(
        unsafe { libc::kill(recurring.0.id() as i32, libc::SIGTERM) },
        0
    );
    let exit = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(exit) = recurring.0.try_wait()? {
                return Ok::<_, std::io::Error>(exit);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    assert!(exit.success());
    states.lock().unwrap().clear();
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let stalled_endpoint = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(MediaServer::new(PartialScanner {
                size: std::fs::metadata(root.join("Artist/Album/000.mp3"))?.len(),
                ids: (0..200)
                    .map(|i| format!("Artist/Album/{i:03}.mp3"))
                    .collect(),
                fail: false,
                stall: true,
            }))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener)),
    );
    let mut stalled = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_mint-pipeline-index"))
            .arg("serve")
            .env_clear()
            .env("DATABASE_URL", database)
            .env("REDIS_URL", redis)
            .env("MEDIA_GRPC_URL", stalled_endpoint)
            .env("EXISTING_MUSIC_DIR", root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while !states
            .lock()
            .unwrap()
            .iter()
            .any(|v| v["state"] == "indexing" && v["indexed"] == 200)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert_eq!(
        unsafe { libc::kill(stalled.0.id() as i32, libc::SIGTERM) },
        0
    );
    let exit = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(exit) = stalled.0.try_wait()? {
                return Ok::<_, std::io::Error>(exit);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    server.abort();
    assert!(exit.success());
    {
        let captured = states.lock().unwrap();
        assert_eq!(captured.last().unwrap()["state"], "error");
        assert_eq!(captured.last().unwrap()["indexed"], 200);
        assert!(captured.last().unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("cancelled"));
        assert!(!captured
            .iter()
            .any(|v| v["state"] == "ready" || v["deleted"] == "mint:stats"));
    }
    assert_eq!(
        redis::cmd("GET")
            .arg("mint:library-index:lock")
            .query_async::<Option<String>>(&mut connection)
            .await?,
        None
    );
    assert_eq!(
        mint_pipeline_index::index(database, redis, endpoint, root).await?,
        205
    );
    states.lock().unwrap().clear();
    sqlx::query("update tracks set existing_codec='shutdown-sentinel'")
        .execute(pool)
        .await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('mint-fs-library-index', 783))")
        .execute(&mut *blocker)
        .await?;
    let mut child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_mint-pipeline-index"))
            .arg("serve")
            .env_clear()
            .env("DATABASE_URL", database)
            .env("REDIS_URL", redis)
            .env("MEDIA_GRPC_URL", endpoint)
            .env("EXISTING_MUSIC_DIR", root)
            .env("MINT_PIPELINE_INDEX_INTERVAL_SECONDS", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let waiting: i64 = sqlx::query_scalar("select count(*) from pg_stat_activity where datname = current_database() and wait_event = 'advisory' and query like '%mint-fs-library-index%'")
                .fetch_one(pool).await?;
            if waiting > 0 { return Ok::<_, anyhow::Error>(()); }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await??;
    assert_eq!(unsafe { libc::kill(child.0.id() as i32, libc::SIGTERM) }, 0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(child.0.try_wait()?.is_none(), "active scan was dropped");
    assert!(!states.lock().unwrap().iter().any(|v| v["state"] == "ready"));
    blocker.commit().await?;
    let exit = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(exit) = child.0.try_wait()? {
                return Ok::<_, std::io::Error>(exit);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    assert!(exit.success());
    {
        let captured = states.lock().unwrap();
        assert_eq!(
            captured
                .iter()
                .filter(|v| v["state"] == "indexing" && v["indexed"] == 0)
                .count(),
            1
        );
        assert_eq!(captured.last().unwrap()["state"], "error");
        assert_eq!(captured.last().unwrap()["indexed"], 200);
        assert!(captured.last().unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("cancelled"));
        assert!(!captured
            .iter()
            .any(|v| v["state"] == "ready" || v["deleted"] == "mint:stats"));
    }
    assert_eq!(
        redis::cmd("GET")
            .arg("mint:library-index:lock")
            .query_async::<Option<String>>(&mut connection)
            .await?,
        None
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "select count(*) from tracks where existing_codec='shutdown-sentinel'"
        )
        .fetch_one(pool)
        .await?,
        5
    );
    sqlx::query("update tracks set existing_codec='mp3' where existing_codec='shutdown-sentinel'")
        .execute(pool)
        .await?;
    states.lock().unwrap().clear();
    let mut blocker = pool.begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('mint-fs-library-index', 783))")
        .execute(&mut *blocker)
        .await?;
    let mut timed_out = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_mint-pipeline-index"))
            .arg("serve")
            .env_clear()
            .env("DATABASE_URL", database)
            .env("REDIS_URL", redis)
            .env("MEDIA_GRPC_URL", endpoint)
            .env("EXISTING_MUSIC_DIR", root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let waiting: i64 = sqlx::query_scalar("select count(*) from pg_stat_activity where datname = current_database() and wait_event = 'advisory' and query like '%mint-fs-library-index%'")
                .fetch_one(pool).await?;
            if waiting > 0 { return Ok::<_, anyhow::Error>(()); }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await??;
    assert_eq!(
        unsafe { libc::kill(timed_out.0.id() as i32, libc::SIGTERM) },
        0
    );
    let exit = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Some(exit) = timed_out.0.try_wait()? {
                return Ok::<_, std::io::Error>(exit);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    blocker.rollback().await?;
    assert!(!exit.success());
    {
        let captured = states.lock().unwrap();
        assert_eq!(captured.last().unwrap()["state"], "error");
        assert!(captured.last().unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("failed"));
        assert!(!captured.iter().any(|v| v["state"] == "ready"));
    }
    assert_eq!(
        redis::cmd("GET")
            .arg("mint:library-index:lock")
            .query_async::<Option<String>>(&mut connection)
            .await?,
        None
    );
    Ok(())
}

async fn real_redis_takeover(
    pool: &sqlx::PgPool,
    database: &str,
    endpoint: &str,
    root: &std::path::Path,
    binary: &str,
) -> Result<()> {
    let dir = root
        .parent()
        .context("missing fixture parent")?
        .join("redis");
    std::fs::create_dir(&dir)?;
    let mut fixture = Fixture {
        dir: dir.clone(),
        child: None,
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let mut command = Command::new(binary);
    command
        .args([
            "--bind",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--save",
            "",
            "--appendonly",
            "no",
            "--dir",
        ])
        .arg(&dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Ok(path) = std::env::var("PIPELINE_TEST_REDIS_LIB_DIR") {
        command.env("LD_LIBRARY_PATH", path);
    }
    fixture.child = Some(command.spawn()?);
    for attempt in 0..100 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            break;
        }
        if attempt == 99 {
            bail!("Redis subprocess did not start");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let redis_url = format!("redis://127.0.0.1:{port}/0");
    let mut redis = redis::Client::open(redis_url.as_str())?
        .get_multiplexed_async_connection()
        .await?;
    redis::cmd("SET")
        .arg("mint:library-index:lock")
        .arg("old-owner")
        .arg("PX")
        .arg(30_000)
        .query_async::<()>(&mut redis)
        .await?;
    let key = "mint-fs:Artist/Album/001.mp3";
    let original: String =
        sqlx::query_scalar("select title from tracks where existing_library_key=$1")
            .bind(key)
            .fetch_one(pool)
            .await?;
    sqlx::query("update tracks set title='Before takeover' where existing_library_key=$1")
        .bind(key)
        .execute(pool)
        .await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('mint-fs-library-index', 783))")
        .execute(&mut *blocker)
        .await?;
    let mut stale = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_mint-pipeline-index"))
            .arg("index")
            .env_clear()
            .env("DATABASE_URL", database)
            .env("REDIS_URL", &redis_url)
            .env("MEDIA_GRPC_URL", endpoint)
            .env("EXISTING_MUSIC_DIR", root)
            .env("MINT_PIPELINE_INDEX_LEASE_TOKEN", "old-owner")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    for attempt in 0..200 {
        let waiting: i64 = sqlx::query_scalar("select count(*) from pg_stat_activity where datname = current_database() and wait_event = 'advisory' and query like '%mint-fs-library-index%'")
            .fetch_one(pool).await?;
        if waiting > 0 {
            break;
        }
        if attempt == 199 {
            bail!("Rust batch did not wait for advisory lock");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let sentinel = r#"{"state":"indexing","indexed":777,"skipped":0}"#;
    redis::cmd("SET")
        .arg("mint:library-index:lock")
        .arg("new-owner")
        .arg("PX")
        .arg(30_000)
        .query_async::<()>(&mut redis)
        .await?;
    redis::cmd("SET")
        .arg("mint:library-index")
        .arg(sentinel)
        .query_async::<()>(&mut redis)
        .await?;
    redis::cmd("SET")
        .arg("mint:stats")
        .arg("new-stats")
        .query_async::<()>(&mut redis)
        .await?;
    blocker.commit().await?;
    let exit = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(exit) = stale.0.try_wait()? {
                return Ok::<_, std::io::Error>(exit);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    assert!(!exit.success());
    assert_eq!(
        sqlx::query_scalar::<_, String>("select title from tracks where existing_library_key=$1")
            .bind(key)
            .fetch_one(pool)
            .await?,
        "Before takeover"
    );
    assert_eq!(
        redis::cmd("GET")
            .arg("mint:library-index")
            .query_async::<String>(&mut redis)
            .await?,
        sentinel
    );
    assert_eq!(
        redis::cmd("GET")
            .arg("mint:stats")
            .query_async::<String>(&mut redis)
            .await?,
        "new-stats"
    );
    assert_eq!(
        redis::cmd("GET")
            .arg("mint:library-index:lock")
            .query_async::<String>(&mut redis)
            .await?,
        "new-owner"
    );
    assert!(
        mint_pipeline_index::index_with_lease(database, &redis_url, endpoint, root, None)
            .await
            .is_err()
    );
    assert_eq!(
        redis::cmd("GET")
            .arg("mint:library-index")
            .query_async::<String>(&mut redis)
            .await?,
        sentinel
    );
    sqlx::query("update tracks set title=$1 where existing_library_key=$2")
        .bind(original)
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}
