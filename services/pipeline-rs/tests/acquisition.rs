#![cfg(target_os = "linux")]

#[allow(dead_code)]
#[path = "../src/acquisition/mod.rs"]
mod acquisition;
#[path = "../src/storage.rs"]
mod storage;
#[path = "support/download_fixture.rs"]
mod download_fixture;

use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use acquisition::{
    choose::Offer,
    offers::{Outcome, Plan, Wanted},
    suppliers::Supplied,
    pick_version_in, preview, AudioLimits, AudioTools, EnqueueResult, Lidarr, Picked, RunOutcome, Worker,
    WorkerConfig,
};
use anyhow::{anyhow, ensure, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    PgPool, Postgres, Row, Transaction,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::{watch, Notify},
    task::JoinHandle,
    time::timeout,
};
use futures_util::future::BoxFuture;
use mint_pipeline_index::spotify_import::{read_once, Refused, Services};
use mint_plugin::{download::ProgressFn, fake::{Fake, Served}, import::{Kind, List, Part, Song as Imported, Why}};
use download_fixture::{serving, serving_video, REFUSED};

const ARTIST: &str = "10000000-0000-4000-8000-000000000001";
const ALBUM: &str = "20000000-0000-4000-8000-000000000001";
const RECORDING: &str = "30000000-0000-4000-8000-000000000001";

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Result<Self> {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            ".acquisition-fixture-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        for name in ["source", "acquired", "original", "outside"] {
            fs::create_dir(path.join(name))?;
        }
        Ok(Self(path))
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::set_permissions(
            self.0.join("source/unreadable.flac"),
            fs::Permissions::from_mode(0o600),
        );
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tool(name: &str) -> Result<PathBuf> {
    let path = PathBuf::from(std::env::var_os(name).ok_or_else(|| anyhow!("Set {name}"))?);
    ensure!(
        path.is_absolute() && path.is_file(),
        "{name} must name an absolute fixture executable"
    );
    Ok(path)
}

fn synthesize(ffmpeg: &Path, file: &Path, codec: &str, title: &str, seconds: u32) -> Result<()> {
    let status = Command::new(ffmpeg)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args(["-nostdin", "-y", "-v", "error", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:duration={seconds}"))
        .args(["-metadata"])
        .arg(format!("title={title}"))
        .args([
            "-metadata",
            "artist=Fixture Artist",
            "-metadata",
            "album=Fixture Album",
        ])
        .args(["-metadata"])
        .arg(format!("MUSICBRAINZ_TRACKID={RECORDING}"))
        .args(["-metadata"])
        .arg(format!("MUSICBRAINZ_RELEASEGROUPID={ALBUM}"))
        .args(["-metadata"])
        .arg(format!("MUSICBRAINZ_ARTISTID={ARTIST}"))
        .args(["-c:a", codec])
        .arg(file)
        .status()?;
    ensure!(status.success(), "synthetic audio generation failed");
    Ok(())
}

async fn isolated_database() -> Result<(PgPool, PgPool, String)> {
    let password_path = std::env::var_os("ACQUISITION_TEST_PG_PASSWORD_FILE")
        .ok_or_else(|| anyhow!("Set ACQUISITION_TEST_PG_PASSWORD_FILE"))?;
    let password = fs::read_to_string(password_path)?;
    let base = PgConnectOptions::new()
        .host("127.0.0.1")
        .port(55439)
        .username("ubuntu")
        .password(password.trim_end())
        .database("postgres");
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(base.clone())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_acq_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("create database \"{db}\" template template0"))
        .execute(&admin)
        .await?;
    let pool = PgPoolOptions::new()
        .max_connections(12)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(base.database(&db))
        .await?;
    mint_bootstrap::migrate(&pool).await?;
    Ok((admin, pool, db))
}

#[derive(Clone, Copy)]
enum Mode {
    Available,
    Missing,
    Forbidden,
}

struct Gate {
    first: AtomicBool,
    entered: Notify,
    release: Notify,
}
impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            first: AtomicBool::new(true),
            entered: Notify::new(),
            release: Notify::new(),
        })
    }
}

struct ProviderData {
    path: String,
    size: u64,
    mode: Mode,
    gate: Option<Arc<Gate>>,
}

struct MockProvider {
    url: String,
    data: Arc<Mutex<ProviderData>>,
    calls: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl MockProvider {
    async fn start(file: &Path) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let data = Arc::new(Mutex::new(ProviderData {
            path: file.to_str().ok_or_else(|| anyhow!("fixture path"))?.into(),
            size: fs::metadata(file)?.len(),
            mode: Mode::Available,
            gate: None,
        }));
        let calls = Arc::new(AtomicUsize::new(0));
        let shared = data.clone();
        let counter = calls.clone();
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let shared = shared.clone();
                let counter = counter.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buffer = [0_u8; 2048];
                    loop {
                        let Ok(Ok(n)) =
                            timeout(Duration::from_secs(5), stream.read(&mut buffer)).await
                        else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        request.extend_from_slice(&buffer[..n]);
                        if request.len() > 16384 {
                            return;
                        }
                        if request.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    counter.fetch_add(1, Ordering::SeqCst);
                    let request = String::from_utf8_lossy(&request);
                    let path = request
                        .lines()
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("");
                    let authorized = request
                        .lines()
                        .any(|line| line.eq_ignore_ascii_case("x-api-key: fixture-key"));
                    let (file, size, mode, gate) = {
                        let data = shared.lock().unwrap();
                        (data.path.clone(), data.size, data.mode, data.gate.clone())
                    };
                    if path.starts_with("/api/v1/artist?") {
                        if let Some(gate) = gate {
                            if gate.first.swap(false, Ordering::SeqCst) {
                                gate.entered.notify_one();
                                gate.release.notified().await;
                            }
                        }
                    }
                    let (status, body) = if !authorized || matches!(mode, Mode::Forbidden) {
                        ("403 Forbidden", json!({"error":"denied"}))
                    } else if path.starts_with("/api/v1/artist?") {
                        (
                            "200 OK",
                            json!([{"id":1,"foreignArtistId":ARTIST,"artistName":"Fixture Artist"}]),
                        )
                    } else if path.starts_with("/api/v1/album?") {
                        (
                            "200 OK",
                            json!([{"id":2,"foreignAlbumId":ALBUM,"artistId":1,"title":"Fixture Album"}]),
                        )
                    } else if path.starts_with("/api/v1/track?") {
                        (
                            "200 OK",
                            json!([{"id":3,"foreignRecordingId":RECORDING,"artistId":1,"albumId":2,
                          "title":"Fixture Song","duration":3000,"hasFile":!matches!(mode, Mode::Missing),"trackFileId":4}]),
                        )
                    } else if path == "/api/v1/trackfile/4" {
                        ("200 OK", json!({"path":file,"size":size}))
                    } else {
                        ("404 Not Found", json!({}))
                    };
                    let body = body.to_string();
                    let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        });
        Ok(Self {
            url,
            data,
            calls,
            task,
        })
    }
    fn file(&self, path: &Path) -> Result<()> {
        let mut data = self.data.lock().unwrap();
        data.path = path.to_str().ok_or_else(|| anyhow!("fixture path"))?.into();
        data.size = fs::metadata(path)?.len();
        Ok(())
    }
    fn mode(&self, mode: Mode) {
        self.data.lock().unwrap().mode = mode;
    }
    fn gate(&self, gate: Option<Arc<Gate>>) {
        self.data.lock().unwrap().gate = gate;
    }
}
impl Drop for MockProvider {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn create_worker(
    dir: &TestDir,
    provider: Option<&MockProvider>,
    ffmpeg: &Path,
    ffprobe: &Path,
) -> Result<Arc<Worker>> {
    let lidarr = provider
        .map(|provider| Lidarr::new(&provider.url, "fixture-key", dir.0.join("source")))
        .transpose()?;
    Ok(Arc::new(Worker::new(WorkerConfig {
        lidarr,
        songs: None,
        acquired_root: dir.0.join("acquired"),
        original_root: Some(dir.0.join("original")),
        tools: AudioTools {
            ffmpeg: ffmpeg.into(),
            ffprobe: ffprobe.into(),
        },
        limits: AudioLimits {
            max_input_bytes: 64 * 1024 * 1024,
            max_pcm_bytes: 64 * 1024 * 1024,
            max_probe_bytes: 256 * 1024,
            max_stderr_bytes: 1024 * 1024,
            max_duration: Duration::from_secs(60),
            timeout: Duration::from_secs(30),
        },
        max_attempts: 3,
        redis_url: None,
        require_library_index: false,
        catalog_url: None,
        music_videos: true,
    })?))
}

async fn user(pool: &PgPool, email: &str, status: &str) -> Result<String> {
    Ok(sqlx::query_scalar(
        "insert into users(email,name,password_hash,status) values($1,'Fixture Member','fixture',$2::user_status) returning id::text",
    ).bind(email).bind(status).fetch_one(pool).await?)
}

async fn track(pool: &PgPool, user: &str) -> Result<String> {
    let id: String = sqlx::query_scalar(
        "insert into tracks(title,artist,album,duration_sec,mb_recording_id,mb_release_group_id,mb_artist_id,stage)
         values('Fixture Song','Fixture Artist','Fixture Album',3,$1,$2,$3,'queued') returning id::text",
    ).bind(RECORDING).bind(ALBUM).bind(ARTIST).fetch_one(pool).await?;
    sqlx::query(
        "insert into user_tracks(user_id,track_id,origin) values($1::uuid,$2::uuid,'request')",
    )
    .bind(user)
    .bind(&id)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn run(worker: &Worker, pool: &PgPool) -> Result<RunOutcome> {
    let (_send, mut stop) = watch::channel(false);
    timeout(Duration::from_secs(60), worker.run_one(pool, &mut stop)).await?
}

async fn state(pool: &PgPool, id: &str) -> Result<(String, Option<String>, String)> {
    let row = sqlx::query(
        "select t.stage::text as stage,t.file_path,j.state from tracks t
         join acquisition_jobs j on j.track_id=t.id where t.id=$1::uuid",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    Ok((
        row.try_get("stage")?,
        row.try_get("file_path")?,
        row.try_get("state")?,
    ))
}

fn hash(file: &Path) -> Result<Vec<u8>> {
    Ok(Sha256::digest(fs::read(file)?).to_vec())
}

async fn ready(pool: &PgPool, id: &str, dir: &TestDir, input: &Path) -> Result<()> {
    let (stage, path, job) = state(pool, id).await?;
    ensure!(
        stage == "ready" && job == "complete",
        "expected completed playable acquisition"
    );
    let path = PathBuf::from(path.ok_or_else(|| anyhow!("missing output"))?);
    ensure!(
        path.starts_with(dir.0.join("acquired")),
        "output escaped the acquired root"
    );
    ensure!(
        hash(&path)? == hash(input)?,
        "finalization changed the authorized audio"
    );
    let row = sqlx::query(
        "select mb_recording_id,mb_release_group_id,mb_artist_id,youtube_video_id,source::text as source,codec
         from tracks where id=$1::uuid",
    ).bind(id).fetch_one(pool).await?;
    ensure!(row.get::<Option<String>, _>("mb_recording_id").as_deref() == Some(RECORDING));
    ensure!(
        row.get::<Option<String>, _>("mb_release_group_id")
            .as_deref()
            == Some(ALBUM)
    );
    ensure!(row.get::<Option<String>, _>("mb_artist_id").as_deref() == Some(ARTIST));
    ensure!(row.get::<Option<String>, _>("youtube_video_id").is_none());
    ensure!(row.get::<Option<String>, _>("source").as_deref() == Some("lidarr"));
    Ok(())
}

async fn single_output(dir: &TestDir, id: &str) -> Result<usize> {
    Ok(fs::read_dir(dir.0.join("acquired"))?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(id))
        .count())
}

async fn exercise(pool: &PgPool, dir: &TestDir, ffmpeg: &Path, ffprobe: &Path) -> Result<()> {
    let source = dir.0.join("source/song.flac");
    let wrong = dir.0.join("source/wrong.flac");
    let lossy = dir.0.join("source/lossy.mp3");
    let original = dir.0.join("original/original.mp3");
    synthesize(ffmpeg, &source, "flac", "Fixture Song", 3)?;
    synthesize(ffmpeg, &wrong, "flac", "Different Song (Live)", 3)?;
    synthesize(ffmpeg, &lossy, "libmp3lame", "Fixture Song", 3)?;
    fs::copy(&lossy, &original)?;
    let mock = MockProvider::start(&source).await?;
    let worker = create_worker(dir, Some(&mock), ffmpeg, ffprobe)?;
    let member = user(pool, "acq-member@example.invalid", "active").await?;

    // Explicit transactional request, complete audio decode and durable finalization.
    let first = track(pool, &member).await?;
    let mut tx = pool.begin().await?;
    ensure!(acquisition::enqueue_in(&mut tx, &first, &member).await? == EnqueueResult::Queued);
    ensure!(
        acquisition::enqueue_in(&mut tx, &first, &member).await? == EnqueueResult::AlreadyQueued
    );
    tx.commit().await?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ready(pool, &first, dir, &source).await?;
    let stages: Vec<String> = sqlx::query_scalar(
        "select stage::text from track_events where track_id=$1::uuid order by id",
    )
    .bind(&first)
    .fetch_all(pool)
    .await?;
    ensure!(
        stages == ["matching", "searching", "importing", "tagging", "ready"],
        "unexpected pipeline transitions"
    );

    // A legacy queued explicit request is admitted without a BullMQ enqueue.
    let legacy = track(pool, &member).await?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ready(pool, &legacy, dir, &source).await?;

    // Transient provider failure is durable, then a later retry succeeds.
    let retry = track(pool, &member).await?;
    mock.mode(Mode::Missing);
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &retry).await?.0 == "queued");
    sqlx::query(
        "update acquisition_jobs set next_attempt_at=clock_timestamp() where track_id=$1::uuid",
    )
    .bind(&retry)
    .execute(pool)
    .await?;
    mock.mode(Mode::Available);
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ready(pool, &retry, dir, &source).await?;
    let attempts: i32 =
        sqlx::query_scalar("select attempts from acquisition_jobs where track_id=$1::uuid")
            .bind(&retry)
            .fetch_one(pool)
            .await?;
    ensure!(attempts == 2, "retry attempt was not persisted");

    // A passing failure outlasts its quick attempts, fails, and is tried again hours later.
    let later = track(pool, &member).await?;
    mock.mode(Mode::Missing);
    for expected in ["queued", "queued", "failed"] {
        ensure!(run(&worker, pool).await? == RunOutcome::Settled);
        ensure!(state(pool, &later).await?.0 == expected);
        sqlx::query("update acquisition_jobs set next_attempt_at=clock_timestamp() where track_id=$1::uuid")
            .bind(&later).execute(pool).await?;
    }
    ensure!(
        run(&worker, pool).await? == RunOutcome::Empty,
        "a failed song was tried again too soon"
    );
    for (attempts, hours) in [(3, 1), (4, 6), (5, 24)] {
        let waiting: bool = sqlx::query_scalar(
            "select attempts=$2 and retry_at between clock_timestamp()+($3-0.1)*interval '1 hour'
               and clock_timestamp()+$3*interval '1 hour' from acquisition_jobs where track_id=$1::uuid",
        )
        .bind(&later)
        .bind(attempts)
        .bind(f64::from(hours))
        .fetch_one(pool)
        .await?;
        ensure!(waiting, "try {attempts} was not followed by a {hours} hour wait");
        if attempts == 5 {
            mock.mode(Mode::Available);
        }
        sqlx::query("update acquisition_jobs set retry_at=clock_timestamp() where track_id=$1::uuid")
            .bind(&later)
            .execute(pool)
            .await?;
        ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    }
    ready(pool, &later, dir, &source).await?;

    // Aborting a worker while an HTTP request is in flight leaves a reclaimable lease.
    let restart = track(pool, &member).await?;
    let gate = Gate::new();
    mock.gate(Some(gate.clone()));
    let a = worker.clone();
    let p = pool.clone();
    let (_stop, mut receiver) = watch::channel(false);
    let task = tokio::spawn(async move { a.run_one(&p, &mut receiver).await });
    timeout(Duration::from_secs(10), gate.entered.notified()).await?;
    task.abort();
    let _ = task.await;
    sqlx::query("update acquisition_jobs set lease_expires_at=clock_timestamp()-interval '1 second' where track_id=$1::uuid")
        .bind(&restart).execute(pool).await?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    gate.release.notify_one();
    mock.gate(None);
    ready(pool, &restart, dir, &source).await?;
    ensure!(
        single_output(dir, &restart).await? == 1,
        "restart produced duplicate outputs"
    );

    // An expired first worker cannot publish after a concurrent takeover.
    let fenced = track(pool, &member).await?;
    let gate = Gate::new();
    mock.gate(Some(gate.clone()));
    let a = worker.clone();
    let p = pool.clone();
    let (_stop, mut receiver) = watch::channel(false);
    let task = tokio::spawn(async move { a.run_one(&p, &mut receiver).await });
    timeout(Duration::from_secs(10), gate.entered.notified()).await?;
    sqlx::query("update acquisition_jobs set lease_expires_at=clock_timestamp()-interval '1 second' where track_id=$1::uuid")
        .bind(&fenced).execute(pool).await?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    gate.release.notify_one();
    ensure!(timeout(Duration::from_secs(20), task).await??? == RunOutcome::Stale);
    mock.gate(None);
    ready(pool, &fenced, dir, &source).await?;
    ensure!(single_output(dir, &fenced).await? == 1);
    let ready_events: i64 = sqlx::query_scalar(
        "select count(*) from track_events where track_id=$1::uuid and stage='ready'",
    )
    .bind(&fenced)
    .fetch_one(pool)
    .await?;
    ensure!(ready_events == 1);

    // Graceful stop releases the claim and preserves a retryable request.
    let cancelled = track(pool, &member).await?;
    let gate = Gate::new();
    mock.gate(Some(gate.clone()));
    let a = worker.clone();
    let p = pool.clone();
    let (stop, mut receiver) = watch::channel(false);
    let task = tokio::spawn(async move { a.run_one(&p, &mut receiver).await });
    timeout(Duration::from_secs(10), gate.entered.notified()).await?;
    stop.send(true)?;
    ensure!(timeout(Duration::from_secs(10), task).await??? == RunOutcome::Stopped);
    gate.release.notify_one();
    mock.gate(None);
    ensure!(state(pool, &cancelled).await?.0 == "queued");
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ready(pool, &cancelled, dir, &source).await?;

    // Revocation and explicit cancellation fence in-flight work.
    let revoked_user = user(pool, "acq-revoked@example.invalid", "active").await?;
    let revoked = track(pool, &revoked_user).await?;
    let gate = Gate::new();
    mock.gate(Some(gate.clone()));
    let a = worker.clone();
    let p = pool.clone();
    let (_stop, mut receiver) = watch::channel(false);
    let task = tokio::spawn(async move { a.run_one(&p, &mut receiver).await });
    timeout(Duration::from_secs(10), gate.entered.notified()).await?;
    sqlx::query("update users set status='disabled' where id=$1::uuid")
        .bind(&revoked_user)
        .execute(pool)
        .await?;
    gate.release.notify_one();
    ensure!(timeout(Duration::from_secs(20), task).await??? == RunOutcome::Stale);
    mock.gate(None);
    sqlx::query("update acquisition_jobs set lease_expires_at=clock_timestamp()-interval '1 second' where track_id=$1::uuid")
        .bind(&revoked).execute(pool).await?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &revoked).await?.0 == "failed");
    ensure!(single_output(dir, &revoked).await? == 0);

    let explicit_cancel = track(pool, &member).await?;
    let gate = Gate::new();
    mock.gate(Some(gate.clone()));
    let a = worker.clone();
    let p = pool.clone();
    let (_stop, mut receiver) = watch::channel(false);
    let task = tokio::spawn(async move { a.run_one(&p, &mut receiver).await });
    timeout(Duration::from_secs(10), gate.entered.notified()).await?;
    let mut tx = pool.begin().await?;
    ensure!(acquisition::cancel_in(&mut tx, &explicit_cancel, &member).await?);
    tx.commit().await?;
    gate.release.notify_one();
    ensure!(timeout(Duration::from_secs(20), task).await??? == RunOutcome::Stale);
    mock.gate(None);
    ensure!(state(pool, &explicit_cancel).await?.2 == "cancelled");

    // An inactive member cannot create a durable job.
    let inactive = user(pool, "acq-pending@example.invalid", "pending").await?;
    let unauthorized = track(pool, &inactive).await?;
    let mut tx = pool.begin().await?;
    ensure!(
        acquisition::enqueue_in(&mut tx, &unauthorized, &inactive).await?
            == EnqueueResult::Unauthorized
    );
    tx.rollback().await?;
    ensure!(run(&worker, pool).await? == RunOutcome::Empty);
    let count: i64 =
        sqlx::query_scalar("select count(*) from acquisition_jobs where track_id=$1::uuid")
            .bind(&unauthorized)
            .fetch_one(pool)
            .await?;
    ensure!(count == 0);

    // Missing recording identity and pinned providers never invent metadata or use a substitute.
    let incomplete = track(pool, &member).await?;
    sqlx::query("update tracks set mb_recording_id=null,album=null where id=$1::uuid")
        .bind(&incomplete)
        .execute(pool)
        .await?;
    let calls = mock.calls.load(Ordering::SeqCst);
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &incomplete).await?.0 == "failed");
    ensure!(mock.calls.load(Ordering::SeqCst) == calls);
    let ids: (Option<String>, Option<String>) =
        sqlx::query_as("select mb_recording_id,album from tracks where id=$1::uuid")
            .bind(&incomplete)
            .fetch_one(pool)
            .await?;
    ensure!(ids == (None, None));
    let pinned = track(pool, &member).await?;
    sqlx::query("update tracks set youtube_video_id='fixture1234' where id=$1::uuid")
        .bind(&pinned)
        .execute(pool)
        .await?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &pinned).await?.0 == "failed");
    ensure!(mock.calls.load(Ordering::SeqCst) == calls);

    // A path outside the provider root, a symlink, unreadable input and wrong tags fail closed.
    let outside = dir.0.join("outside/song.flac");
    fs::copy(&source, &outside)?;
    let bad_path = track(pool, &member).await?;
    mock.file(&outside)?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &bad_path).await?.0 == "failed");
    let link = dir.0.join("source/link.flac");
    symlink(&outside, &link)?;
    let bad_link = track(pool, &member).await?;
    mock.file(&link)?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &bad_link).await?.0 == "failed");
    let unreadable = dir.0.join("source/unreadable.flac");
    fs::copy(&source, &unreadable)?;
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000))?;
    let bad_permissions = track(pool, &member).await?;
    mock.file(&unreadable)?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &bad_permissions).await?.0 == "failed");
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o600))?;
    let bad_tags = track(pool, &member).await?;
    mock.file(&wrong)?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &bad_tags).await?.0 == "failed");
    for id in [&bad_path, &bad_link, &bad_permissions, &bad_tags] {
        ensure!(single_output(dir, id).await? == 0);
    }

    // A provider refusal is explicit and never mistaken for a successful import.
    let refused = track(pool, &member).await?;
    mock.file(&source)?;
    mock.mode(Mode::Forbidden);
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &refused).await?.0 == "failed");
    mock.mode(Mode::Available);

    // Format upgrades are separate; an inferior candidate keeps the original.
    let original_hash = hash(&original)?;
    let upgrade = track(pool, &member).await?;
    sqlx::query(
        "update tracks set existing_library_key=$2,existing_file_path=$3,file_path=$3,
         existing_codec='mp3',existing_duration_sec=3,codec='mp3' where id=$1::uuid",
    )
    .bind(&upgrade)
    .bind(format!("mint-fs:{upgrade}"))
    .bind(original.to_str())
    .execute(pool)
    .await?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ready(pool, &upgrade, dir, &source).await?;
    ensure!(hash(&original)? == original_hash, "original was modified");
    let detail: Option<String> = sqlx::query_scalar("select detail from tracks where id=$1::uuid")
        .bind(&upgrade)
        .fetch_one(pool)
        .await?;
    ensure!(detail.is_some_and(|s| s.contains("provenance")));
    let no_upgrade = track(pool, &member).await?;
    sqlx::query(
        "update tracks set existing_library_key=$2,existing_file_path=$3,file_path=$3,
         existing_codec='mp3',existing_duration_sec=3,codec='mp3' where id=$1::uuid",
    )
    .bind(&no_upgrade)
    .bind(format!("mint-fs:{no_upgrade}"))
    .bind(original.to_str())
    .execute(pool)
    .await?;
    mock.file(&lossy)?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    let (stage, path, job) = state(pool, &no_upgrade).await?;
    ensure!(stage == "ready" && path.as_deref() == original.to_str() && job == "failed");
    ensure!(hash(&original)? == original_hash);
    ensure!(single_output(dir, &no_upgrade).await? == 0);

    // A missing provider reports an actionable failure rather than fake success.
    let unavailable_worker = create_worker(dir, None, ffmpeg, ffprobe)?;
    let unconfigured = track(pool, &member).await?;
    ensure!(run(&unavailable_worker, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &unconfigured).await?.0 == "failed");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the task-owned local PostgreSQL and trusted fixture audio tools"]
async fn isolated_authorized_acquisition() -> Result<()> {
    let ffmpeg = tool("ACQUISITION_TEST_FFMPEG")?;
    let ffprobe = tool("ACQUISITION_TEST_FFPROBE")?;
    let dir = TestDir::new()?;
    let (admin, pool, db) = isolated_database().await?;
    let result = exercise(&pool, &dir, &ffmpeg, &ffprobe).await;
    pool.close().await;
    let drop_result = sqlx::query(&format!("drop database \"{db}\" with (force)"))
        .execute(&admin)
        .await;
    admin.close().await;
    drop_result?;
    result
}

async fn enqueue_races(pool: &PgPool) -> Result<()> {
    let member = user(pool, "acq-lock-order@example.invalid", "active").await?;
    let dir = TestDir::new()?;
    let worker = create_worker(&dir, None, Path::new("/bin/true"), Path::new("/bin/true"))?;
    for (previous, running) in [
        (None, false),
        (None, true),
        (Some("failed"), false),
        (Some("cancelled"), false),
        (Some("complete"), false),
    ] {
        let id = track(pool, &member).await?;
        if let Some(state) = previous {
            sqlx::query("insert into acquisition_jobs(track_id,requested_by,state) values($1::uuid,$2::uuid,$3)")
                .bind(&id).bind(&member).bind(state).execute(pool).await?;
        }

        let mut producer = pool.begin().await?;
        sqlx::query("select id from tracks where id=$1::uuid for update")
            .bind(&id)
            .execute(&mut *producer)
            .await?;
        let producer_pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
            .fetch_one(&mut *producer)
            .await?;
        ensure!(run(&worker, pool).await? == RunOutcome::Empty);

        let other_pool = pool.clone();
        let other_id = id.clone();
        let other_member = member.clone();
        let (pid_tx, pid_rx) = tokio::sync::oneshot::channel();
        let other = tokio::spawn(async move {
            let mut tx = other_pool.begin().await?;
            let pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
                .fetch_one(&mut *tx)
                .await?;
            let _ = pid_tx.send(pid);
            let result = acquisition::enqueue_in(&mut tx, &other_id, &other_member).await?;
            tx.commit().await?;
            Ok::<_, anyhow::Error>(result)
        });
        let other_pid = pid_rx.await?;
        timeout(Duration::from_secs(5), async {
            loop {
                let blocked: bool = sqlx::query_scalar("select $1=any(pg_blocking_pids($2))")
                    .bind(producer_pid)
                    .bind(other_pid)
                    .fetch_one(pool)
                    .await?;
                if blocked {
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .context("concurrent enqueue did not block on the producer")??;
        ensure!(
            timeout(
                Duration::from_secs(3),
                acquisition::enqueue_in(&mut producer, &id, &member)
            )
            .await??
                == EnqueueResult::Queued
        );
        if running {
            sqlx::query("update acquisition_jobs set state='running',attempts=3,lease_token='40000000-0000-4000-8000-000000000001',lease_expires_at=clock_timestamp()+interval '1 minute' where track_id=$1::uuid")
                .bind(&id).execute(&mut *producer).await?;
        }
        producer.commit().await?;
        ensure!(timeout(Duration::from_secs(5), other).await??? == EnqueueResult::AlreadyQueued);
        if running {
            let (state, attempts, token): (String, i32, Option<String>) = sqlx::query_as(
                "select state,attempts,lease_token::text from acquisition_jobs where track_id=$1::uuid",
            ).bind(&id).fetch_one(pool).await?;
            ensure!(
                state == "running"
                    && attempts == 3
                    && token.as_deref() == Some("40000000-0000-4000-8000-000000000001")
            );
        } else {
            ensure!(state(pool, &id).await?.2 == "queued");
        }
        sqlx::query("update tracks set stage='ready' where id=$1::uuid")
            .bind(&id)
            .execute(pool)
            .await?;
        sqlx::query("update acquisition_jobs set state='complete',lease_token=null,lease_expires_at=null where track_id=$1::uuid")
            .bind(id).execute(pool).await?;
    }
    Ok(())
}

async fn admission_race(pool: &PgPool) -> Result<()> {
    let dir = TestDir::new()?;
    let source = dir.0.join("source/input");
    fs::write(&source, b"fixture")?;
    let mock = MockProvider::start(&source).await?;
    let gate = Gate::new();
    mock.gate(Some(gate.clone()));
    let worker = create_worker(
        &dir,
        Some(&mock),
        Path::new("/bin/true"),
        Path::new("/bin/true"),
    )?;
    let member = user(pool, "acq-admit-order@example.invalid", "active").await?;
    let id = track(pool, &member).await?;
    sqlx::query("insert into acquisition_jobs(track_id,requested_by,state) values($1::uuid,$2::uuid,'failed')")
        .bind(&id).bind(&member).execute(pool).await?;

    let mut blocker = pool.begin().await?;
    sqlx::query("select track_id from acquisition_jobs where track_id=$1::uuid for update")
        .bind(&id)
        .execute(&mut *blocker)
        .await?;
    let blocker_pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(&mut *blocker)
        .await?;
    let worker_pool = pool.clone();
    let (stop, mut receiver) = watch::channel(false);
    let mut task = tokio::spawn(async move {
        timeout(
            Duration::from_secs(15),
            worker.run_one(&worker_pool, &mut receiver),
        )
        .await?
    });
    let admit_pid: i32 = timeout(Duration::from_secs(5), async {
        loop {
            let pid = sqlx::query_scalar(
                "select pid from pg_stat_activity where datname=current_database()
                 and query like '%with candidates as (%' and $1=any(pg_blocking_pids(pid))",
            )
            .bind(blocker_pid)
            .fetch_optional(pool)
            .await?;
            if let Some(pid) = pid {
                return Ok::<_, anyhow::Error>(pid);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("admission did not block on the held job")??;
    let other_pool = pool.clone();
    let other_id = id.clone();
    let other_member = member.clone();
    let (pid_tx, pid_rx) = tokio::sync::oneshot::channel();
    let other = tokio::spawn(async move {
        let mut tx = other_pool.begin().await?;
        let pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await?;
        let _ = pid_tx.send(pid);
        let result = acquisition::enqueue_in(&mut tx, &other_id, &other_member).await?;
        tx.commit().await?;
        Ok::<_, anyhow::Error>(result)
    });
    let other_pid = pid_rx.await?;
    timeout(Duration::from_secs(5), async {
        loop {
            let blocked: bool = sqlx::query_scalar("select $1=any(pg_blocking_pids($2))")
                .bind(admit_pid)
                .bind(other_pid)
                .fetch_one(pool)
                .await?;
            if blocked {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("enqueue did not block on the admitted track")??;
    blocker.commit().await?;
    ensure!(timeout(Duration::from_secs(5), other).await??? == EnqueueResult::AlreadyQueued);
    tokio::select! {
        outcome = &mut task => ensure!(outcome?? == RunOutcome::Empty),
        entered = timeout(Duration::from_secs(5), gate.entered.notified()) => {
            entered.context("worker did not reach provider")?;
            stop.send(true)?;
            ensure!(timeout(Duration::from_secs(10), task).await??? == RunOutcome::Stopped);
        }
    }
    Ok(())
}

async fn cancellation_race(pool: &PgPool) -> Result<()> {
    let member = user(pool, "acq-cancel-order@example.invalid", "active").await?;
    let id = track(pool, &member).await?;
    sqlx::query("insert into acquisition_jobs(track_id,requested_by,state) values($1::uuid,$2::uuid,'queued')")
        .bind(&id).bind(&member).execute(pool).await?;
    let mut producer = pool.begin().await?;
    sqlx::query("select id from tracks where id=$1::uuid for update")
        .bind(&id)
        .execute(&mut *producer)
        .await?;
    let producer_pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(&mut *producer)
        .await?;
    let other_pool = pool.clone();
    let other_id = id.clone();
    let other_member = member.clone();
    let (pid_tx, pid_rx) = tokio::sync::oneshot::channel();
    let other = tokio::spawn(async move {
        let mut tx = other_pool.begin().await?;
        let pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await?;
        let _ = pid_tx.send(pid);
        let result = acquisition::cancel_in(&mut tx, &other_id, &other_member).await?;
        tx.commit().await?;
        Ok::<_, anyhow::Error>(result)
    });
    let other_pid = pid_rx.await?;
    timeout(Duration::from_secs(5), async {
        loop {
            let blocked: bool = sqlx::query_scalar("select $1=any(pg_blocking_pids($2))")
                .bind(producer_pid)
                .bind(other_pid)
                .fetch_one(pool)
                .await?;
            if blocked {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("cancellation did not block on the producer")??;
    ensure!(
        timeout(
            Duration::from_secs(3),
            acquisition::enqueue_in(&mut producer, &id, &member)
        )
        .await??
            == EnqueueResult::AlreadyQueued
    );
    producer.commit().await?;
    ensure!(timeout(Duration::from_secs(5), other).await???);
    ensure!(state(pool, &id).await?.2 == "cancelled");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires task-owned local PostgreSQL"]
async fn enqueue_serializes_with_admission_and_existing_jobs() -> Result<()> {
    let (admin, pool, db) = isolated_database().await?;
    let result = async {
        enqueue_races(&pool).await?;
        admission_race(&pool).await?;
        cancellation_race(&pool).await
    }
    .await;
    pool.close().await;
    let drop_result = sqlx::query(&format!("drop database \"{db}\" with (force)"))
        .execute(&admin)
        .await;
    admin.close().await;
    drop_result?;
    result
}

async fn youtube_track(pool: &PgPool, member: &str, video: &str, verified: bool) -> Result<String> {
    ensure!(
        acquisition::valid_video_id(video),
        "invalid fixture source ID"
    );
    let evidence = json!({
        "version":1,"provider":"ytmusic","video_id":video,
        "music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":3,
        "title":"Fixture Song","artist":"Fixture Artist","album":"Fixture Album",
        "artist_ids":["UC0000000000000000000000"]
    });
    // All at once, so a running worker cannot take the song half made.
    let mut tx = pool.begin().await?;
    let id: String = sqlx::query_scalar(
        "INSERT INTO tracks(title,artist,album,duration_sec,catalog_song_key,youtube_video_id,source,stage)
         VALUES('Fixture Song','Fixture Artist','Fixture Album',3,$1,$2,'cobalt','queued') RETURNING id::text",
    ).bind(format!("ytmusic:global:song:{video}")).bind(video).fetch_one(&mut *tx).await?;
    sqlx::query(
        "INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1::uuid,$2::uuid,'request')",
    )
    .bind(member)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    acquisition::enqueue_in(&mut tx, &id, member).await?;
    if verified {
        sqlx::query("UPDATE acquisition_jobs SET source_snapshot=$2 WHERE track_id=$1::uuid")
            .bind(&id)
            .bind(evidence)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(id)
}

async fn exercise_youtube(
    pool: &PgPool,
    dir: &TestDir,
    ffmpeg: &Path,
    ffprobe: &Path,
) -> Result<()> {
    let member = user(pool, "youtube-member@example.invalid", "active").await?;
    let scratch = dir.0.join("youtube-scratch");
    fs::create_dir(&scratch)?;
    fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700))?;
    for (video, format, codec, valid_audio, verified) in [
        ("fixture_001", "m4a", "aac", true, true),
        ("fixture_002", "webm", "libopus", true, true),
        ("fixture_003", "m4a", "aac", false, true),
        ("fixture_004", "m4a", "aac", true, false),
    ] {
        let input = dir.0.join("source").join(format!("{video}.{format}"));
        synthesize(ffmpeg, &input, codec, "Fixture Song", 3)?;
        let named = if format == "webm" { "opus" } else { "mp4a.40.2" };
        let provider = serving(
            if valid_audio {
                fs::read(&input)?
            } else {
                Vec::new()
            },
            named,
        )
        .await;
        let worker = Worker::new(WorkerConfig {
            lidarr: None,
            songs: Some(acquisition::Songs::new(&provider.local(), scratch.clone())?),
            acquired_root: dir.0.join("acquired"),
            original_root: Some(dir.0.join("original")),
            tools: AudioTools {
                ffmpeg: ffmpeg.into(),
                ffprobe: ffprobe.into(),
            },
            limits: AudioLimits {
                max_input_bytes: 64 * 1024 * 1024,
                max_pcm_bytes: 64 * 1024 * 1024,
                max_probe_bytes: 256 * 1024,
                max_stderr_bytes: 1024 * 1024,
                max_duration: Duration::from_secs(60),
                timeout: Duration::from_secs(30),
            },
            max_attempts: 1,
            redis_url: None,
            require_library_index: false,
        catalog_url: None,
        music_videos: true,
        })?;
        let id = youtube_track(pool, &member, video, verified).await?;
        ensure!(run(&worker, pool).await? == RunOutcome::Settled);
        let (stage, path, job) = state(pool, &id).await?;
        if valid_audio && verified {
            ensure!(
                stage == "ready" && job == "complete",
                "downloaded audio did not become playable"
            );
            let path = PathBuf::from(path.ok_or_else(|| anyhow!("download output missing"))?);
            ensure!(path.starts_with(dir.0.join("acquired")));
            if format == "webm" {
                ensure!(
                    path.extension().is_some_and(|e| e == "opus"),
                    "WebM was not converted to Ogg Opus"
                );
                ensure!(
                    fs::read(&path)?.starts_with(b"OggS"),
                    "Converted audio is not an Ogg file"
                );
            } else {
                ensure!(hash(&path)? == hash(&input)?);
            }
            ensure!(fs::metadata(&path)?.permissions().mode() & 0o222 == 0);
            let row = sqlx::query(
                "SELECT source::text AS source,youtube_video_id,mb_recording_id,mb_release_group_id,mb_artist_id
                 FROM tracks WHERE id=$1::uuid",
            ).bind(&id).fetch_one(pool).await?;
            ensure!(row.get::<String, _>("source") == "cobalt");
            ensure!(row.get::<String, _>("youtube_video_id") == video);
            for column in ["mb_recording_id", "mb_release_group_id", "mb_artist_id"] {
                ensure!(
                    row.get::<Option<String>, _>(column).is_none(),
                    "plugin import invented MusicBrainz identity"
                );
            }
        } else {
            ensure!(
                stage == "failed" && job == "failed" && path.is_none(),
                "Invalid pinned source became playable"
            );
            if verified {
                let error: String =
                    sqlx::query_scalar("SELECT error FROM tracks WHERE id=$1::uuid")
                        .bind(&id)
                        .fetch_one(pool)
                        .await?;
                ensure!(
                    error.contains("no audio"),
                    "Empty-stream failure was not reported"
                );
            } else {
                ensure!(
                    provider.calls().is_empty(),
                    "Unverified pinned source reached the plugin"
                );
            }
        }
        ensure!(
            fs::read_dir(&scratch)?.next().is_none(),
            "plugin import leaked scratch files"
        );
    }
    let input = dir.0.join("source/fixture_006.m4a");
    synthesize(ffmpeg, &input, "aac", "Fixture Song", 3)?;
    let gate = Gate::new();
    let hook_gate = gate.clone();
    let provider = serving(fs::read(&input)?, "mp4a.40.2").await;
    provider.before(move |_| {
        let gate = hook_gate.clone();
        async move {
            if gate.first.swap(false, Ordering::SeqCst) {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
        }
    });
    let worker = Arc::new(Worker::new(WorkerConfig {
        lidarr: None,
        songs: Some(acquisition::Songs::new(&provider.local(), scratch.clone())?),
        acquired_root: dir.0.join("acquired"),
        original_root: Some(dir.0.join("original")),
        tools: AudioTools {
            ffmpeg: ffmpeg.into(),
            ffprobe: ffprobe.into(),
        },
        limits: AudioLimits {
            max_input_bytes: 64 * 1024 * 1024,
            max_pcm_bytes: 64 * 1024 * 1024,
            max_probe_bytes: 256 * 1024,
            max_stderr_bytes: 1024 * 1024,
            max_duration: Duration::from_secs(60),
            timeout: Duration::from_secs(30),
        },
        max_attempts: 1,
        redis_url: None,
        require_library_index: false,
        catalog_url: None,
        music_videos: true,
    })?);
    let id = youtube_track(pool, &member, "fixture_006", true).await?;
    let before = fs::read_dir(dir.0.join("acquired"))?.count();
    let task_pool = pool.clone();
    let task = tokio::spawn(async move { run(&worker, &task_pool).await });
    timeout(Duration::from_secs(10), gate.entered.notified()).await?;
    sqlx::query(
        "UPDATE acquisition_jobs SET source_snapshot=jsonb_set(source_snapshot,'{title}','\"Different Recording\"')
         WHERE track_id=$1::uuid",
    ).bind(&id).execute(pool).await?;
    gate.release.notify_one();
    ensure!(
        task.await?? == RunOutcome::Stale,
        "Changed source evidence did not fence delivery"
    );
    ensure!(
        state(pool, &id).await?.1.is_none(),
        "Changed source evidence published audio"
    );
    ensure!(fs::read_dir(dir.0.join("acquired"))?.count() == before);
    ensure!(fs::read_dir(&scratch)?.next().is_none());
    Ok(())
}

/// A catalog that knows one official album upload of the fixture song.
async fn catalog(video: &'static str) -> Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let page = |kind: &str, sort: &str| json!({"has_more": false, "results": [{
        "source": "ytmusic", "kind": kind, "provider_id": video, "video_id": video,
        "audio_verified": true, "music_video_type": format!("MUSIC_VIDEO_TYPE_{sort}"),
        "title": "Fixture Song", "artist": "Fixture Artist", "album": "Catalog Album",
        "duration_seconds": 3, "artist_ids": ["UC0000000000000000000000"]
    }]})
    .to_string();
    let (songs, video_page) = (page("song", "ATV"), page("video", "OMV"));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = [0; 4096];
            let count = socket.read(&mut request).await.unwrap_or(0);
            let body = if String::from_utf8_lossy(&request[..count]).contains("kind=video") { &video_page } else { &songs };
            let _ = socket
                .write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes())
                .await;
        }
    });
    Ok(origin)
}

/// A version somebody picks replaces the audio but not the song.
async fn exercise_picks(
    pool: &PgPool,
    build: &impl Fn(Option<String>) -> Result<Arc<Worker>>,
    member: &str,
    id: &str,
    youtube: &Fake,
) -> Result<()> {
    let version = |video: &str, title: &str| {
        acquisition::PinnedSong::from_snapshot(&json!({
            "version":1,"provider":"ytmusic","video_id":video,"music_video_type":"MUSIC_VIDEO_TYPE_ATV",
            "duration_seconds":3,"title":title,"artist":"Fixture Artist","album":"Picked Album",
            "artist_ids":["UC0000000000000000000000"]
        }))
        .unwrap()
    };
    let pick = |id: String, source: acquisition::PinnedSong| async move {
        let mut tx = pool.begin().await?;
        let picked = pick_version_in(&mut tx, &id, member, &source, Some("https://covers.example/new.jpg")).await?;
        tx.commit().await?;
        Ok::<_, anyhow::Error>(picked)
    };
    let song = |id: String| async move {
        Ok::<_, anyhow::Error>(
            sqlx::query_as::<_, (String, String, String, Vec<String>, Option<String>, Option<String>)>(
                "SELECT t.file_path,t.youtube_video_id,t.title,t.blocked_video_ids,t.artwork_url,j.swap_error
                 FROM tracks t JOIN acquisition_jobs j ON j.track_id=t.id WHERE t.id=$1::uuid",
            )
            .bind(id)
            .fetch_one(pool)
            .await?,
        )
    };
    let worker = build(None)?;
    let (_send, mut stop) = watch::channel(false);
    let (file, video, ..) = song(id.into()).await?;
    sqlx::query("INSERT INTO music_likes(user_id,track_id) VALUES($1::uuid,$2::uuid)")
        .bind(member).bind(id).execute(pool).await?;
    sqlx::query("INSERT INTO lyric_matches(user_id,track_id,offset_ms) VALUES($1::uuid,$2::uuid,500)")
        .bind(member).bind(id).execute(pool).await?;
    sqlx::query("INSERT INTO track_lyrics(track_id,lyrics) VALUES($1::uuid,'Studio words')").bind(id).execute(pool).await?;

    ensure!(!worker.swap_one(pool, &mut stop).await?, "nothing was picked");
    ensure!(pick(id.into(), version(&video, "Fixture Song")).await? == Picked::Unavailable, "the same one");
    ensure!(pick(id.into(), version("uploads_003", "Fixture Song")).await? == Picked::Taken);

    // One that can't be had leaves the song as it was and says why.
    ensure!(pick(id.into(), version(REFUSED, "Fixture Song")).await? == Picked::Coming);
    ensure!(worker.swap_one(pool, &mut stop).await?);
    let now = song(id.into()).await?;
    ensure!(now.0 == file && now.1 == video && now.5.is_some(), "{now:?}");
    ensure!(!worker.swap_one(pool, &mut stop).await?, "tried twice");

    ensure!(pick(id.into(), version("uploads_020", "Fixture Song (Live)")).await? == Picked::Coming);
    ensure!(Path::new(&file).is_file(), "the old audio plays until the new one is here");
    ensure!(worker.swap_one(pool, &mut stop).await?);
    let (path, now, title, blocked, artwork, error) = song(id.into()).await?;
    ensure!(path != file && Path::new(&path).is_file() && !Path::new(&file).exists());
    ensure!((now.as_str(), title.as_str(), error) == ("uploads_020", "Fixture Song (Live)", None));
    ensure!(artwork.as_deref() == Some("https://covers.example/new.jpg"));
    ensure!(!blocked.contains(&video), "the studio version can be asked for as its own song");
    let kept: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM music_likes WHERE track_id=$1::uuid),(SELECT count(*) FROM lyric_matches WHERE track_id=$1::uuid),
           (SELECT count(*) FROM track_lyrics WHERE track_id=$1::uuid)",
    ).bind(id).fetch_one(pool).await?;
    ensure!(kept == (1, 0, 0), "{kept:?}");

    // The same recording from elsewhere: the wrong upload leads here from now on, and a song that
    // never arrived is downloaded.
    let failed = youtube_track(pool, member, REFUSED, true).await?;
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    ensure!(pick(failed.clone(), version("uploads_021", "Fixture Song")).await? == Picked::Coming);
    ensure!(run(&worker, pool).await? == RunOutcome::Settled);
    let (path, now, _, blocked, ..) = song(failed).await?;
    ensure!(Path::new(&path).is_file() && now == "uploads_021" && blocked == [REFUSED]);

    let (audio, kind) = preview(&youtube.downloader(), "uploads_022").await.map_err(|e| anyhow!("{e}"))?;
    ensure!(kind == "audio/webm" && !audio.is_empty());
    sqlx::query("UPDATE tracks SET quality_checked_at=now()").execute(pool).await?;
    Ok(())
}

async fn exercise_uploads(pool: &PgPool, dir: &TestDir, ffmpeg: &Path, ffprobe: &Path) -> Result<()> {
    let member = user(pool, "uploads-member@example.invalid", "active").await?;
    let scratch = dir.0.join("uploads-scratch");
    fs::create_dir(&scratch)?;
    fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700))?;
    let input = dir.0.join("source/uploads.webm");
    synthesize(ffmpeg, &input, "libopus", "Fixture Song", 3)?;
    // Counts downloads in flight, and holds each long enough for others to overlap it.
    let flight = Arc::new((std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0)));
    let counted = flight.clone();
    let youtube = serving(fs::read(&input)?, "opus").await;
    youtube.before(move |call| {
        let counted = counted.clone();
        async move {
            if call.what != "audio" {
                return;
            }
            let now = counted.0.fetch_add(1, Ordering::SeqCst) + 1;
            counted.1.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(400)).await;
            counted.0.fetch_sub(1, Ordering::SeqCst);
        }
    });
    let build_with = |youtube: &Fake, catalog_url: Option<String>| -> Result<Arc<Worker>> {
        Ok(Arc::new(Worker::new(WorkerConfig {
            lidarr: None,
            songs: Some(acquisition::Songs::new(&youtube.local(), scratch.clone())?),
            acquired_root: dir.0.join("acquired"),
            original_root: Some(dir.0.join("original")),
            tools: AudioTools {
                ffmpeg: ffmpeg.into(),
                ffprobe: ffprobe.into(),
            },
            limits: AudioLimits {
                max_input_bytes: 64 * 1024 * 1024,
                max_pcm_bytes: 64 * 1024 * 1024,
                max_probe_bytes: 256 * 1024,
                max_stderr_bytes: 1024 * 1024,
                max_duration: Duration::from_secs(60),
                timeout: Duration::from_secs(30),
            },
            max_attempts: 1,
            redis_url: None,
            require_library_index: false,
            catalog_url,
            music_videos: false,
        })?))
    };
    let build = |catalog_url| build_with(&youtube, catalog_url);
    let pinned = |id: String| async move {
        Ok::<_, anyhow::Error>(
            sqlx::query_as::<_, (String, String, Vec<String>, String)>(
                "SELECT t.stage::text,t.youtube_video_id,t.blocked_video_ids,j.source_snapshot->>'video_id'
                 FROM tracks t JOIN acquisition_jobs j ON j.track_id=t.id WHERE t.id=$1::uuid",
            )
            .bind(id)
            .fetch_one(pool)
            .await?,
        )
    };

    // Without another upload, one the source won't play fails as before.
    let id = youtube_track(pool, &member, REFUSED, true).await?;
    ensure!(run(&*build(None)?, pool).await? == RunOutcome::Settled);
    ensure!(pinned(id.clone()).await?.0 == "failed");
    // With one, the same request plays it, on that upload's own evidence.
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE tracks SET stage='queued' WHERE id=$1::uuid").bind(&id).execute(&mut *tx).await?;
    acquisition::enqueue_in(&mut tx, &id, &member).await?;
    tx.commit().await?;
    ensure!(run(&*build(Some(catalog("uploads_001").await?))?, pool).await? == RunOutcome::Settled);
    let (stage, video, blocked, evidence) = pinned(id.clone()).await?;
    ensure!(stage == "ready" && video == "uploads_001" && evidence == video, "{stage} {video} {evidence}");
    ensure!(blocked == [REFUSED]);
    // The song keeps the name of the plugin that sent it, and so do songs saved before that was kept.
    let origin = |id: String| async move {
        Ok::<_, anyhow::Error>(
            sqlx::query_scalar::<_, Option<serde_json::Value>>("SELECT origin FROM tracks WHERE id=$1::uuid")
                .bind(id)
                .fetch_one(pool)
                .await?,
        )
    };
    ensure!(origin(id.clone()).await? == Some(json!({"from":"Fake"})));
    let saved = |source: &'static str, origin: Option<serde_json::Value>| async move {
        Ok::<_, anyhow::Error>(
            sqlx::query_scalar::<_, String>(
                "INSERT INTO tracks(title,artist,source,stage,file_path,origin)
                 VALUES('Saved Song','Fixture Artist',$1::source,'ready','/nowhere/'||gen_random_uuid()||'.opus',$2) RETURNING id::text",
            )
            .bind(source)
            .bind(origin)
            .fetch_one(pool)
            .await?,
        )
    };
    let old = saved("cobalt", None).await?;
    let other = saved("cobalt", Some(json!({"from":"Demo"}))).await?;
    let own = json!({"from":"Demo","link":null,"license":"CC BY 4.0","credit":"Someone"});
    let plugin = saved("lidarr", Some(own.clone())).await?;
    let unnamed = saved("lidarr", None).await?;
    ensure!(build(None)?.name_saved_songs(pool).await? == 1);
    ensure!(origin(old.clone()).await? == Some(json!({"from":"Fake"})));
    ensure!(origin(other.clone()).await? == Some(json!({"from":"Demo"})), "a second plugin renamed a song");
    ensure!(origin(plugin.clone()).await? == Some(own));
    ensure!(origin(unnamed.clone()).await?.is_none());
    sqlx::query("DELETE FROM tracks WHERE id = ANY($1::uuid[])").bind([old, other, plugin, unnamed]).execute(pool).await?;
    // Asking for the refused upload again reaches the song that replaced it.
    let asked = |video: &str| acquisition::PinnedSong::from_snapshot(&json!({
        "version":1,"provider":"ytmusic","video_id":video,"music_video_type":"MUSIC_VIDEO_TYPE_OMV",
        "duration_seconds":3,"title":"Fixture Song","artist":"Fixture Artist","album":null,
        "artist_ids":["UC0000000000000000000000"]
    })).unwrap();
    let mut tx = pool.begin().await?;
    ensure!(acquisition::current_source_in(&mut tx, asked(REFUSED)).await?.video_id == "uploads_001");
    ensure!(acquisition::current_source_in(&mut tx, asked("uploads_009")).await?.video_id == "uploads_009");
    tx.rollback().await?;

    // A music video later gives way to the album's own audio, unless another song already owns
    // that or it doesn't play.
    for (asked, offered, expected) in [
        ("uploads_002", "uploads_003", "uploads_003"),
        ("uploads_004", "uploads_001", "uploads_004"),
        ("uploads_005", REFUSED, "uploads_005"),
    ] {
        let id = youtube_track(pool, &member, asked, true).await?;
        sqlx::query("UPDATE acquisition_jobs SET source_snapshot=jsonb_set(source_snapshot,'{music_video_type}','\"MUSIC_VIDEO_TYPE_OMV\"') WHERE track_id=$1::uuid")
            .bind(&id).execute(pool).await?;
        let worker = build(Some(catalog(offered).await?))?;
        ensure!(run(&worker, pool).await? == RunOutcome::Settled);
        ensure!(pinned(id.clone()).await?.1 == asked);
        sqlx::query("UPDATE tracks SET quality_checked_at=now() WHERE id<>$1::uuid").bind(&id).execute(pool).await?;
        let (_send, mut stop) = watch::channel(false);
        ensure!(worker.upgrade_one(pool, &mut stop).await? == (asked != expected), "{asked}");
        let (stage, video, ..) = pinned(id).await?;
        ensure!(stage == "ready" && video == expected, "{asked}: {stage} {video}");
    }

    // Thin audio is replaced once, and the file it replaces goes away.
    let before = youtube.calls().len();
    let upgrader = build(None)?;
    let (_send, mut stop) = watch::channel(false);
    sqlx::query("UPDATE tracks SET quality_checked_at=now()").execute(pool).await?;
    ensure!(!upgrader.upgrade_one(pool, &mut stop).await?);
    ensure!(youtube.calls().len() == before, "nothing was due");
    sqlx::query("UPDATE tracks SET quality_checked_at=null,bytes=bytes/4 WHERE id=$1::uuid").bind(&id).execute(pool).await?;
    let old = state(pool, &id).await?.1.unwrap();
    // Somebody waiting for a song holds it back; a song Mint queued by itself doesn't.
    let queued = youtube_track(pool, &member, "uploads_011", true).await?;
    ensure!(!upgrader.upgrade_one(pool, &mut stop).await?, "went ahead of a request");
    sqlx::query("UPDATE acquisition_jobs SET background=true WHERE track_id=$1::uuid").bind(&queued).execute(pool).await?;
    ensure!(upgrader.upgrade_one(pool, &mut stop).await?, "thin audio was kept");
    sqlx::query("DELETE FROM tracks WHERE id=$1::uuid").bind(&queued).execute(pool).await?;
    let (stage, path, _) = state(pool, &id).await?;
    ensure!(stage == "ready" && path.as_deref() != Some(&old) && Path::new(&path.unwrap()).is_file());
    ensure!(!Path::new(&old).exists(), "the replaced file was left behind");
    ensure!(!upgrader.upgrade_one(pool, &mut stop).await?, "checked twice");

    exercise_picks(pool, &build, &member, &id, &youtube).await?;

    // A plugin that is down, or runs without its downloads, costs a song nothing, even on its only
    // attempt: what was asked for, picked or due for a look waits until the plugin is back.
    let quiet = Fake::without_downloads().await;
    let idle = build_with(&quiet, None)?;
    let mut down = serving(Vec::new(), "opus").await;
    down.stop().await;
    let stranded = build_with(&down, None)?;
    let song = youtube_track(pool, &member, "uploads_015", true).await?;
    for worker in [&idle, &stranded] {
        sqlx::query("UPDATE acquisition_jobs SET background=false,next_attempt_at=now() WHERE track_id=$1::uuid").bind(&song).execute(pool).await?;
        ensure!(run(worker, pool).await? == RunOutcome::Settled);
        let waits: (String, i32, String, Option<String>) = sqlx::query_as(
            "SELECT j.state::text,j.attempts,t.detail,t.error FROM acquisition_jobs j JOIN tracks t ON t.id=j.track_id WHERE t.id=$1::uuid",
        ).bind(&song).fetch_one(pool).await?;
        ensure!(waits == ("queued".into(), 0, "Waiting for Fake.".into(), None), "{waits:?}");
        sqlx::query("UPDATE tracks SET quality_checked_at=null,bytes=1 WHERE id=$1::uuid").bind(&id).execute(pool).await?;
        sqlx::query("UPDATE acquisition_jobs SET background=true WHERE track_id=$1::uuid").bind(&song).execute(pool).await?;
        ensure!(!worker.upgrade_one(pool, &mut stop).await?);
        let unseen: bool = sqlx::query_scalar("SELECT quality_checked_at IS NULL FROM tracks WHERE id=$1::uuid").bind(&id).fetch_one(pool).await?;
        ensure!(unseen, "a look was used up");
    }
    sqlx::query("UPDATE tracks SET quality_checked_at=now()").execute(pool).await?;
    let mut tx = pool.begin().await?;
    let version = asked("uploads_016");
    ensure!(pick_version_in(&mut tx, &id, &member, &version, None).await? == Picked::Coming);
    tx.commit().await?;
    ensure!(!stranded.swap_one(pool, &mut stop).await?);
    ensure!(build(None)?.swap_one(pool, &mut stop).await?, "the pick was lost");
    ensure!(pinned(id.clone()).await?.1 == "uploads_016");
    sqlx::query("UPDATE acquisition_jobs SET next_attempt_at=now() WHERE track_id=$1::uuid").bind(&song).execute(pool).await?;
    ensure!(run(&*build(None)?, pool).await? == RunOutcome::Settled);
    ensure!(pinned(song).await?.0 == "ready");
    sqlx::query("UPDATE tracks SET quality_checked_at=now()").execute(pool).await?;

    // Without room nothing is claimed or swapped; the request waits for space.
    let waiting = youtube_track(pool, &member, "uploads_010", true).await?;
    let full = Worker::with_room(Arc::into_inner(build(None)?).unwrap(), |_| false);
    sqlx::query("UPDATE tracks SET quality_checked_at=null,bytes=1 WHERE id=$1::uuid").bind(&id).execute(pool).await?;
    ensure!(run(&full, pool).await? == RunOutcome::Empty);
    ensure!(!full.upgrade_one(pool, &mut stop).await?);
    ensure!(state(pool, &waiting).await?.0 == "queued");
    ensure!(run(&*build(None)?, pool).await? == RunOutcome::Settled);
    ensure!(state(pool, &waiting).await?.0 == "ready");
    sqlx::query("UPDATE tracks SET quality_checked_at=now()").execute(pool).await?;

    // A song whose file has gone is fetched again, and the files nothing uses go; a file of a song
    // Mint doesn't know stays, and so does everything when most of the folder is missing.
    let tidy = build(None)?;
    let acquired = dir.0.join("acquired");
    tidy.tidy_settled(pool, Duration::ZERO).await?;
    let lost = state(pool, &id).await?.1.unwrap();
    let kept = state(pool, &waiting).await?.1.unwrap();
    let token = "00000000-0000-4000-8000-00000000000a";
    let leftover = acquired.join(format!("{waiting}-{token}.opus"));
    let unknown = acquired.join(format!("{token}-{token}.opus"));
    fs::rename(&lost, &leftover)?;
    fs::write(&unknown, "someone's")?;
    // A plugin's song, which Mint can't simply download again, still loses the file that a better copy replaced.
    let plugin: String = sqlx::query_scalar(
        "INSERT INTO tracks(title,artist,stage,catalog_song_key) VALUES('Plugin Song','Fixture Artist','ready','plugin:fixture') RETURNING id::text",
    ).fetch_one(pool).await?;
    let (plugin_now, plugin_old) = (acquired.join(format!("{plugin}-{RECORDING}.flac")), acquired.join(format!("{plugin}-{token}.flac")));
    fs::write(&plugin_now, "plays")?;
    fs::write(&plugin_old, "replaced")?;
    sqlx::query("UPDATE tracks SET file_path=$2 WHERE id=$1::uuid").bind(&plugin).bind(plugin_now.to_str()).execute(pool).await?;
    // The length of what arrived differs a little from the source's.
    sqlx::query("UPDATE tracks SET duration_sec=4 WHERE id=$1::uuid").bind(&id).execute(pool).await?;
    let done = tidy.tidy(pool).await?;
    ensure!((done.queued, done.deleted) == (1, 0), "{done:?}");
    ensure!(state(pool, &id).await?.0 == "queued");
    let done = tidy.tidy_settled(pool, Duration::ZERO).await?;
    ensure!((done.queued, done.deleted) == (0, 2), "{done:?}");
    ensure!(!leftover.exists() && unknown.exists() && Path::new(&kept).exists());
    ensure!(!plugin_old.exists() && plugin_now.exists());
    sqlx::query("DELETE FROM tracks WHERE id=$1::uuid").bind(&plugin).execute(pool).await?;
    fs::remove_file(&plugin_now)?;
    ensure!(run(&tidy, pool).await? == RunOutcome::Settled);
    let (stage, path, _) = state(pool, &id).await?;
    ensure!(stage == "ready" && Path::new(&path.unwrap()).is_file());
    let away = dir.0.join("unplugged");
    fs::create_dir(&away)?;
    let files = || -> Result<Vec<PathBuf>> { Ok(fs::read_dir(&acquired)?.map(|f| f.map(|f| f.path())).collect::<std::io::Result<_>>()?) };
    for file in files()? {
        fs::rename(&file, away.join(file.file_name().unwrap()))?;
    }
    ensure!(tidy.tidy(pool).await? == Default::default(), "an empty folder started downloads");
    for file in fs::read_dir(&away)? {
        let file = file?.path();
        fs::rename(&file, acquired.join(file.file_name().unwrap()))?;
    }
    sqlx::query("UPDATE tracks SET quality_checked_at=now()").execute(pool).await?;

    // The running worker wakes at once, works on several songs and downloads two at a time.
    let (send, stop) = watch::channel(false);
    let worker = build(None)?;
    let task_pool = pool.clone();
    let task = tokio::spawn(async move { worker.run(&task_pool, stop).await });
    tokio::time::sleep(Duration::from_millis(700)).await;
    flight.1.store(0, Ordering::SeqCst);
    let started = std::time::Instant::now();
    for video in ["uploads_011", "uploads_012", "uploads_013", "uploads_014"] {
        youtube_track(pool, &member, video, true).await?;
    }
    timeout(Duration::from_secs(20), async {
        loop {
            let left: i64 = sqlx::query_scalar("SELECT count(*) FROM acquisition_jobs WHERE state IN ('queued','running')")
                .fetch_one(pool).await?;
            if left == 0 {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    println!("four songs in {:?}", started.elapsed());
    ensure!(flight.1.load(Ordering::SeqCst) == 2, "downloads at once: {}", flight.1.load(Ordering::SeqCst));
    let first: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM min(e.created_at)-min(t.created_at))::float8 FROM tracks t JOIN track_events e ON e.track_id=t.id
         WHERE t.youtube_video_id LIKE 'uploads_01%' AND e.stage='matching'",
    ).fetch_one(pool).await?;
    ensure!(first < 0.5, "an idle worker took {first} s to notice a song");
    send.send(true)?;
    timeout(Duration::from_secs(10), task).await???;
    ensure!(fs::read_dir(&scratch)?.next().is_none(), "leaked scratch files");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires task-owned local PostgreSQL and trusted fixture audio tools"]
async fn isolated_uploads_upgrades_and_lanes() -> Result<()> {
    let ffmpeg = tool("ACQUISITION_TEST_FFMPEG")?;
    let ffprobe = tool("ACQUISITION_TEST_FFPROBE")?;
    let dir = TestDir::new()?;
    let (admin, pool, db) = isolated_database().await?;
    let result = exercise_uploads(&pool, &dir, &ffmpeg, &ffprobe).await;
    pool.close().await;
    let drop_result = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)")).execute(&admin).await;
    admin.close().await;
    drop_result?;
    result
}

async fn exercise_plays(pool: &PgPool) -> Result<()> {
    let member = user(pool, "plays-member@example.invalid", "active").await?;
    let song = |title: &'static str, stage: &'static str| {
        sqlx::query_scalar::<_, String>(
            "INSERT INTO tracks(title,artist,duration_sec,stage,existing_file_path) VALUES($1,'Fixture Artist',200,$2::stage,
               CASE WHEN $2='ready' THEN '/synthetic/'||$1||'.flac' END) RETURNING id::text",
        )
        .bind(title)
        .bind(stage)
        .fetch_one(pool)
    };
    let often = song("Often Heard", "ready").await?;
    let once = song("Heard Once", "ready").await?;
    let coming = song("Still Coming", "queued").await?;
    let (_send, stop) = watch::channel(false);
    for round in 0..2 {
        let import: String = sqlx::query_scalar(
            "INSERT INTO spotify_imports(user_id,status,provider,confirmed_at) VALUES($1::uuid,'running','list',now()) RETURNING id::text",
        ).bind(&member).fetch_one(pool).await?;
        let source: String = sqlx::query_scalar(
            "INSERT INTO spotify_import_sources(import_id,kind,provider_id,title,selected,state) VALUES($1::uuid,'plays','plays','Your plays',true,'fetched') RETURNING id::text",
        ).bind(&import).fetch_one(pool).await?;
        for (position, (title, plays)) in [
            ("Often Heard", json!([[28000000, 190], [28000010, 40], [28000020, 9000]])),
            ("Heard Once", json!([[28000005, 190]])),
            ("Still Coming", json!([[28000006, 190]])),
            ("Unknown Here", json!([[28000007, 190]])),
            // Worth downloading: waits for the catalog instead of being left out.
            ("Wanted Here", json!([[28000008, 190], [28000018, 190], [28000028, 190]])),
        ].into_iter().enumerate() {
            sqlx::query("INSERT INTO spotify_import_items(import_id,source_id,position,kind,title,artists,plays) VALUES($1::uuid,$2::uuid,$3,'song',$4,'[\"Fixture Artist\"]',$5)")
                .bind(&import).bind(&source).bind(position as i32).bind(title).bind(plays).execute(pool).await?;
        }
        mint_pipeline_index::spotify_import_items::tick(pool, mint_pipeline_index::acquisition::import_resolution::Sources { catalog: None, authorized: true, plugins: None }, &stop).await?;
        let left: Vec<(String, String, bool)> = sqlx::query_as(
            "SELECT title,status,plays IS NULL FROM spotify_import_items WHERE import_id=$1::uuid ORDER BY position",
        ).bind(&import).fetch_all(pool).await?;
        let left: Vec<_> = left.iter().map(|(title, status, moved)| (title.as_str(), status.as_str(), *moved)).collect();
        ensure!(left == [("Often Heard", "imported", true), ("Heard Once", "imported", true), ("Still Coming", "imported", true), ("Wanted Here", "pending", false)], "{left:?}");
        let heard: Vec<(String, i32, bool, i64)> = sqlx::query_as(
            "SELECT track_id::text,listened_ms,completed,extract(epoch FROM created_at)::bigint FROM music_history WHERE user_id=$1::uuid ORDER BY created_at",
        ).bind(&member).fetch_all(pool).await?;
        let minute = 28_000_000 * 60;
        ensure!(heard == [
            (often.clone(), 190_000, true, minute),
            (once.clone(), 190_000, true, minute + 300),
            (coming.clone(), 190_000, true, minute + 360),
            (often.clone(), 40_000, false, minute + 600),
            (often.clone(), 200_000, true, minute + 1200),
        ], "round {round}: {heard:?}");
    }
    let library: Vec<String> = sqlx::query_scalar("SELECT track_id::text FROM user_tracks WHERE user_id=$1::uuid")
        .bind(&member).fetch_all(pool).await?;
    ensure!(library == [often], "only songs played a lot belong in the library");
    // The reader looks at every open state, and rests when there is none.
    let gone = user(pool, "plays-gone@example.invalid", "disabled").await?;
    for status in ["authorizing", "scanning", "ready", "running"] {
        sqlx::query("UPDATE spotify_imports SET status='done'").execute(pool).await?;
        let import: String = sqlx::query_scalar("INSERT INTO spotify_imports(user_id,status) VALUES($1::uuid,$2) RETURNING id::text")
            .bind(&gone).bind(status).fetch_one(pool).await?;
        mint_pipeline_index::spotify_import::read_once(pool, "unused", &Library, &stop).await?;
        let now: String = sqlx::query_scalar("SELECT status FROM spotify_imports WHERE id=$1::uuid").bind(&import).fetch_one(pool).await?;
        ensure!(now == "cancelled", "{status} import of a closed account is {now}");
    }
    Ok(())
}

/// A service with one library: the token says who asks, and how it goes.
struct Library;

impl Services for Library {
    fn lists<'a>(&'a self, service: &'a str, token: &'a str, after: Option<&'a str>) -> BoxFuture<'a, Result<Part<List>, Refused>> {
        Box::pin(async move {
            assert_eq!(service, "demo");
            if token == "gone" {
                return Err(Refused { why: Why::Expired, message: "Sign in again.".into() });
            }
            let list = |kind, id: &str, title: &str, total| List { kind, id: id.into(), title: title.into(), owner: Some("Ada".into()), artists: vec!["Fixture Artist".into()], total };
            Ok(match after {
                None => Part { entries: vec![list(Kind::Liked, "liked", "Liked Songs", 2), list(Kind::Playlist, "none", "Nothing", 0)], next: Some("more".into()), warning: Some("One is missing.".into()) },
                Some("more") => Part { entries: ["road", "secret", "tired", "late"].map(|id| list(Kind::Playlist, id, id, 3)).into_iter().chain([list(Kind::Album, "album", "An Album", 2)]).collect(), next: None, warning: None },
                Some(other) => panic!("{other}"),
            })
        })
    }

    fn songs<'a>(&'a self, _: &'a str, token: &'a str, kind: Kind, id: &'a str, after: Option<&'a str>) -> BoxFuture<'a, Result<Part<Imported>, Refused>> {
        Box::pin(async move {
            assert_eq!(token, "good");
            let song = |title: &str| Imported { title: title.into(), artists: vec!["Fixture Artist".into()], album: Some("An Album".into()), duration_ms: Some(200_000), ..Imported::default() };
            let refused = |why, message: &str| Err(Refused { why, message: message.into() });
            Ok(match (kind, id, after) {
                (Kind::Liked, _, None) => Part { entries: vec![song("One")], next: Some("1".into()), warning: None },
                (Kind::Liked, _, Some("1")) => Part { entries: vec![Imported { unavailable: Some("Not a music track.".into()), ..song("Two") }], next: None, warning: None },
                (Kind::Album, ..) => Part { entries: vec![song("One"), song("Two")], next: None, warning: None },
                (_, "road", _) => Part { entries: vec![song("Three"), Imported { artists: Vec::new(), ..song("Four") }], next: None, warning: None },
                (_, "secret", _) => return refused(Why::Denied, "Not yours."),
                (_, "tired", _) => return refused(Why::RateLimited, "Come back later."),
                (_, other, _) => panic!("{other} must not be asked for after the service wanted a pause"),
            })
        })
    }
}

/// Somebody signed in, chose from what is there, and what could be read waits to be matched.
async fn exercise_service(pool: &PgPool) -> Result<()> {
    // `good` and `gone`, sealed with a key of 42s.
    use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine};
    let key = STANDARD.encode([42; 32]);
    let sealed = |text: &str| {
        use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
        let mut body = text.as_bytes().to_vec();
        let tag = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[42; 32]).unwrap()).seal_in_place_separate_tag(Nonce::assume_unique_for_key([1; 12]), Aad::empty(), &mut body).unwrap();
        format!("{}.{}.{}", URL_SAFE_NO_PAD.encode([1; 12]), URL_SAFE_NO_PAD.encode(tag.as_ref()), URL_SAFE_NO_PAD.encode(body))
    };
    let (_send, stop) = watch::channel(false);
    let member = user(pool, "service@example.invalid", "active").await?;
    let begin = |token: &str| {
        sqlx::query_scalar::<_, String>("INSERT INTO spotify_imports(user_id,status,provider,service_name,access_token_enc) VALUES($1::uuid,'scanning','demo','Demo',$2) RETURNING id::text")
            .bind(member.clone()).bind(sealed(token)).fetch_one(pool)
    };
    let read = || async { read_once(pool, &key, &Library, &stop).await };
    let state = |id: String| async move {
        anyhow::Ok(sqlx::query_as::<_, (String, Option<String>, Option<String>, bool)>("SELECT status,error,error_kind,access_token_enc IS NULL FROM spotify_imports WHERE id=$1::uuid").bind(id).fetch_one(pool).await?)
    };
    let (gone, import) = (begin("gone").await?, begin("good").await?);
    read().await?;
    ensure!(state(gone).await? == ("failed".into(), Some("Sign in again.".into()), Some("expired".into()), true));
    ensure!(state(import.clone()).await? == ("ready".into(), Some("One is missing.".into()), None, false), "{:?}", state(import.clone()).await?);
    let sources = || async { anyhow::Ok(sqlx::query_as::<_, (String, String, Option<String>, i32)>("SELECT provider_id,state,error,total FROM spotify_import_sources WHERE import_id=$1::uuid ORDER BY provider_id").bind(&import).fetch_all(pool).await?) };
    let found: Vec<(String, String)> = sources().await?.into_iter().map(|(id, state, ..)| (id, state)).collect();
    ensure!(found == ["album", "late", "liked", "none", "road", "secret", "tired"].map(|id| (id.to_owned(), if id == "none" { "empty" } else { "ready" }.to_owned())), "{found:?}");

    // As confirming does it. They are read by title: An Album, late, Liked Songs, road, secret, tired.
    sqlx::query("DELETE FROM spotify_import_sources WHERE import_id=$1::uuid AND provider_id='none'").bind(&import).execute(pool).await?;
    sqlx::query("UPDATE spotify_import_sources SET state='pending',selected=true,title=CASE provider_id WHEN 'late' THEN 'zzz' ELSE title END WHERE import_id=$1::uuid").bind(&import).execute(pool).await?;
    sqlx::query("UPDATE spotify_imports SET status='running' WHERE id=$1::uuid").bind(&import).execute(pool).await?;
    read().await?;
    ensure!(state(import.clone()).await? == ("running".into(), Some("One is missing.".into()), None, true), "the sign-in is forgotten");
    let read_now = sources().await?;
    let expected = [("album", "fetched", None, 2), ("late", "rate_limited", Some("Come back later."), 3), ("liked", "fetched", None, 2), ("road", "fetched", None, 2), ("secret", "unavailable", Some("Not yours."), 3), ("tired", "rate_limited", Some("Come back later."), 3)]
        .map(|(id, state, error, total)| (id.to_owned(), state.to_owned(), error.map(str::to_owned), total));
    ensure!(read_now == expected, "{read_now:?}");
    let items: Vec<(String, String, Option<String>, Option<i32>)> = sqlx::query_as("SELECT title,status,reason,jsonb_array_length(album_tracks) FROM spotify_import_items WHERE import_id=$1::uuid ORDER BY title").bind(&import).fetch_all(pool).await?;
    let expected = [("An Album", "pending", None, Some(2)), ("Four", "failed", Some("No artist was given for this song."), None), ("One", "pending", None, None), ("Three", "pending", None, None), ("Two", "failed", Some("Not a music track."), None)]
        .map(|(title, status, reason, tracks)| (title.to_owned(), status.to_owned(), reason.map(str::to_owned), tracks));
    ensure!(items == expected, "{items:?}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires task-owned local PostgreSQL"]
async fn isolated_service() -> Result<()> {
    let (admin, pool, db) = isolated_database().await?;
    let result = exercise_service(&pool).await;
    pool.close().await;
    let drop_result = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)")).execute(&admin).await;
    admin.close().await;
    drop_result?;
    result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires task-owned local PostgreSQL"]
async fn isolated_imported_plays() -> Result<()> {
    let (admin, pool, db) = isolated_database().await?;
    let result = exercise_plays(&pool).await;
    pool.close().await;
    let drop_result = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)")).execute(&admin).await;
    admin.close().await;
    drop_result?;
    result
}

async fn exercise_videos(pool: &PgPool, dir: &TestDir, ffmpeg: &Path, ffprobe: &Path) -> Result<()> {
    use acquisition::videos;
    let member = user(pool, "video-member@example.invalid", "active").await?;
    let scratch = dir.0.join("video-scratch");
    fs::create_dir(&scratch)?;
    fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700))?;
    let sound = dir.0.join("source/video.m4a");
    synthesize(ffmpeg, &sound, "aac", "Fixture Song", 3)?;
    let picture = dir.0.join("source/video.mp4");
    ensure!(std::process::Command::new(ffmpeg)
        .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=64x36:rate=10:duration=3"])
        .args(["-pix_fmt", "yuv420p", "-c:v", "libx264"])
        .arg(&picture)
        .status()?
        .success());
    let youtube = serving_video(Served {
        picture: fs::read(&picture)?,
        ..Served::audio(fs::read(&sound)?, "mp4a.40.2")
    })
    .await;
    let origin = catalog("fixture_020").await?;
    let worker = Worker::new(WorkerConfig {
        lidarr: None,
        songs: Some(acquisition::Songs::new(&youtube.local(), scratch)?),
        acquired_root: dir.0.join("acquired"),
        original_root: Some(dir.0.join("original")),
        tools: AudioTools {
            ffmpeg: ffmpeg.into(),
            ffprobe: ffprobe.into(),
        },
        limits: AudioLimits {
            max_input_bytes: 64 * 1024 * 1024,
            max_pcm_bytes: 64 * 1024 * 1024,
            max_probe_bytes: 256 * 1024,
            max_stderr_bytes: 1024 * 1024,
            max_duration: Duration::from_secs(60),
            timeout: Duration::from_secs(30),
        },
        max_attempts: 1,
        redis_url: None,
        require_library_index: false,
        catalog_url: None,
        music_videos: true,
    })?;
    let id = youtube_track(pool, &member, "fixture_021", true).await?;
    let path = || {
        sqlx::query_scalar::<_, Option<String>>("SELECT file_path FROM music_videos WHERE track_id=$1::uuid")
            .bind(&id)
            .fetch_one(pool)
    };

    ensure!(videos::want(pool, &id).await?.is_none(), "never looked up");
    let look = |artist: &'static str| videos::state(pool, &origin, &id, "Fixture Song", artist, 3);
    ensure!(look("Other Artist").await? == "none");
    ensure!(look("Fixture Artist").await? == "none", "not asked again yet");
    ensure!(videos::want(pool, &id).await?.as_deref() == Some("none"));
    sqlx::query("UPDATE music_videos SET checked_at=now()-interval '40 days'").execute(pool).await?;
    ensure!(look("Fixture Artist").await? == "available");
    ensure!(!worker.video_one(pool).await?, "nothing is fetched until someone switches");

    ensure!(videos::want(pool, &id).await?.as_deref() == Some("preparing"));
    ensure!(videos::want(pool, &id).await?.as_deref() == Some("preparing"));
    ensure!(worker.video_one(pool).await?);
    ensure!(look("Fixture Artist").await? == "ready");
    let file = path().await?.context("video file")?;
    let probed = std::process::Command::new(ffprobe)
        .args(["-v", "error", "-show_entries", "stream=codec_name", "-of", "csv=p=0"])
        .arg(&file)
        .output()?;
    ensure!(String::from_utf8(probed.stdout)? == "h264\naac\n");
    let bytes = fs::read(&file)?;
    let at = |name: &[u8]| bytes.windows(4).position(|b| b == name);
    ensure!(at(b"moov") < at(b"mdat"), "playable from the first bytes");
    ensure!(!worker.video_one(pool).await?, "still watched");

    // Unwatched videos go, and can come back.
    sqlx::query("UPDATE music_videos SET watched_at=now()-interval '90 days'").execute(pool).await?;
    ensure!(worker.video_one(pool).await?);
    ensure!(!Path::new(&file).exists() && look("Fixture Artist").await? == "available");

    // Turning music videos off frees their space at once.
    videos::want(pool, &id).await?;
    ensure!(worker.video_one(pool).await?);
    let file = path().await?.context("video file")?;
    ensure!(worker.drop_all(pool).await? == 1 && !Path::new(&file).exists());

    // One the source won't play is no longer offered.
    sqlx::query("UPDATE music_videos SET video_id='genericerr1'").execute(pool).await?;
    videos::want(pool, &id).await?;
    ensure!(worker.video_one(pool).await?);
    ensure!(look("Fixture Artist").await? == "none");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires task-owned local PostgreSQL and trusted fixture audio tools"]
async fn isolated_music_videos() -> Result<()> {
    let ffmpeg = tool("ACQUISITION_TEST_FFMPEG")?;
    let ffprobe = tool("ACQUISITION_TEST_FFPROBE")?;
    let dir = TestDir::new()?;
    let (admin, pool, db) = isolated_database().await?;
    let result = exercise_videos(&pool, &dir, &ffmpeg, &ffprobe).await;
    pool.close().await;
    let drop_result = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)")).execute(&admin).await;
    admin.close().await;
    drop_result?;
    result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires task-owned local PostgreSQL and trusted fixture audio tools"]
async fn isolated_youtube_acquisition() -> Result<()> {
    let ffmpeg = tool("ACQUISITION_TEST_FFMPEG")?;
    let ffprobe = tool("ACQUISITION_TEST_FFPROBE")?;
    let dir = TestDir::new()?;
    let (admin, pool, db) = isolated_database().await?;
    let result = exercise_youtube(&pool, &dir, &ffmpeg, &ffprobe).await;
    pool.close().await;
    let drop_result = sqlx::query(&format!("DROP DATABASE \"{db}\" with (force)"))
        .execute(&admin)
        .await;
    admin.close().await;
    drop_result?;
    result
}

/// Other sources that all have the song, as a plan names them, and what came of each attempt.
struct Sources {
    /// Name and file. The song's own source has none here, because the worker fetches from it itself.
    files: Vec<(&'static str, Option<PathBuf>)>,
    /// How each attempt went, and which codec the file had.
    seen: Mutex<Vec<(String, Option<String>)>>,
    asked: AtomicUsize,
}

impl acquisition::suppliers::Suppliers for Sources {
    fn any(&self) -> BoxFuture<'_, bool> {
        Box::pin(async { false })
    }

    fn search<'a>(&'a self, _: &'a str) -> BoxFuture<'a, acquisition::suppliers::Offers> {
        Box::pin(async { Default::default() })
    }

    fn admit<'a>(&'a self, _: &'a mut Transaction<'_, Postgres>, _: &'a str, _: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(async { Ok(None) })
    }

    fn fetch(&self) {}

    fn compare<'a>(&'a self, wanted: &'a Wanted) -> BoxFuture<'a, Option<Plan>> {
        Box::pin(async move {
            self.asked.fetch_add(1, Ordering::Relaxed);
            assert_eq!((wanted.song.title.as_str(), wanted.song.duration_ms), ("Fixture Song", Some(3000)));
            if self.files.is_empty() {
                return None;
            }
            let offers = self.files.iter().map(|(name, file)| Offer { source: if file.is_none() { wanted.source.clone() } else { (*name).into() }, name: (*name).into(), seconds: 3, ..Offer::default() });
            let offers: Vec<_> = offers.collect();
            Some(Plan { order: (0..offers.len()).collect(), own: self.files.iter().position(|(_, file)| file.is_none()), offers, ..Plan::default() })
        })
    }

    fn download<'a>(&'a self, _: &'a Wanted, plan: &'a Plan, at: usize, _: ProgressFn) -> BoxFuture<'a, std::result::Result<Supplied, String>> {
        Box::pin(async move {
            assert_eq!(plan.offers[at].name, self.files[at].0);
            let file = fs::File::open(self.files[at].1.as_ref().expect("not the own source")).map_err(|_| "Gone".to_owned())?;
            let bytes = file.metadata().map_err(|_| "Gone".to_owned())?.len();
            Ok(Supplied { file, bytes, start_ms: 12, fetch_ms: 34 })
        })
    }

    fn settled<'a>(&'a self, outcome: Outcome<'a>) -> BoxFuture<'a, ()> {
        let codec = outcome.saved.and_then(|(quality, _)| quality.codec.clone());
        self.seen.lock().unwrap().push((outcome.source.to_owned(), codec));
        Box::pin(async {})
    }
}

async fn exercise_sources(pool: &PgPool, dir: &TestDir, ffmpeg: &Path, ffprobe: &Path) -> Result<()> {
    let member = user(pool, "sources-member@example.invalid", "active").await?;
    let scratch = dir.0.join("sources-scratch");
    fs::create_dir(&scratch)?;
    fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700))?;
    let made = |name: &str, codec: &str, seconds: u32| {
        let file = dir.0.join("source").join(name);
        synthesize(ffmpeg, &file, codec, "Fixture Song", seconds).map(|()| file)
    };
    let (good, long, own) = (made("good.flac", "flac", 3)?, made("long.flac", "flac", 12)?, made("own.m4a", "aac", 3)?);
    let junk = dir.0.join("source/junk.flac");
    fs::write(&junk, b"no music")?;
    let gone = dir.0.join("source/gone.flac");
    let provider = serving(fs::read(&own)?, "mp4a.40.2").await;
    let program = provider.plugin().key();
    let cases: Vec<(&str, Vec<(&'static str, Option<PathBuf>)>, Vec<(&str, Option<&str>)>, usize)> = vec![
        ("sources_001", vec![("other", Some(good.clone())), ("own", None)], vec![("other", Some("flac"))], 0),
        ("sources_002", vec![("gone", Some(gone)), ("junk", Some(junk)), ("long", Some(long)), ("own", None)], vec![("gone", None), ("junk", None), ("long", None), (&program, Some("aac"))], 1),
        ("sources_003", Vec::new(), vec![(&program, Some("aac"))], 1),
    ];
    for (video, files, expected, own) in cases {
        let sources = Arc::new(Sources { files, seen: Mutex::default(), asked: AtomicUsize::new(0) });
        let worker = Worker::new(WorkerConfig {
            lidarr: None,
            songs: Some(acquisition::Songs::new(&provider.local(), scratch.clone())?),
            acquired_root: dir.0.join("acquired"),
            original_root: Some(dir.0.join("original")),
            tools: AudioTools { ffmpeg: ffmpeg.into(), ffprobe: ffprobe.into() },
            limits: AudioLimits {
                max_input_bytes: 64 * 1024 * 1024,
                max_pcm_bytes: 64 * 1024 * 1024,
                max_probe_bytes: 256 * 1024,
                max_stderr_bytes: 1024 * 1024,
                max_duration: Duration::from_secs(60),
                timeout: Duration::from_secs(30),
            },
            max_attempts: 1,
            redis_url: None,
            require_library_index: false,
            catalog_url: None,
            music_videos: true,
        })?
        .with_suppliers(sources.clone());
        let id = youtube_track(pool, &member, video, true).await?;
        let before = provider.count("audio");
        ensure!(run(&worker, pool).await? == RunOutcome::Settled);
        let (stage, path, job) = state(pool, &id).await?;
        ensure!(stage == "ready" && job == "complete", "{video}: {stage}");
        ensure!(Path::new(path.as_deref().unwrap_or_default()).exists() && single_output(dir, &id).await? == 1, "{video}");
        let seen = sources.seen.lock().unwrap().clone();
        let seen: Vec<_> = seen.iter().map(|(source, codec)| (source.as_str(), codec.as_deref())).collect();
        ensure!(seen == expected, "{video}: {seen:?}");
        ensure!(provider.count("audio") - before == own && sources.asked.load(Ordering::Relaxed) == 1, "{video}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires task-owned local PostgreSQL and trusted fixture audio tools"]
async fn isolated_choice_between_sources() -> Result<()> {
    let ffmpeg = tool("ACQUISITION_TEST_FFMPEG")?;
    let ffprobe = tool("ACQUISITION_TEST_FFPROBE")?;
    let dir = TestDir::new()?;
    let (admin, pool, db) = isolated_database().await?;
    let result = exercise_sources(&pool, &dir, &ffmpeg, &ffprobe).await;
    pool.close().await;
    let drop_result = sqlx::query(&format!("DROP DATABASE \"{db}\" with (force)"))
        .execute(&admin)
        .await;
    admin.close().await;
    drop_result?;
    result
}

/// An import never holds up somebody else's, or a song asked for by itself.
async fn exercise_turns(pool: &PgPool) -> Result<()> {
    let first = user(pool, "turns-first@example.invalid", "active").await?;
    let second = user(pool, "turns-second@example.invalid", "active").await?;
    let third = user(pool, "turns-third@example.invalid", "active").await?;
    let mut expected = Vec::new();
    for (owner, bulk, background) in [
        (&third, false, true),
        (&first, true, false),
        (&first, true, false),
        (&first, true, false),
        (&second, true, false),
        (&second, true, false),
        (&third, true, false),
        (&first, false, false),
    ] {
        let id = track(pool, owner).await?;
        let mut tx = pool.begin().await?;
        let queued = if bulk {
            acquisition::enqueue_bulk_in(&mut tx, &id, owner).await?
        } else {
            acquisition::enqueue_in(&mut tx, &id, owner).await?
        };
        ensure!(queued == EnqueueResult::Queued);
        sqlx::query("update acquisition_jobs set background=$2 where track_id=$1::uuid")
            .bind(&id)
            .bind(background)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        expected.push(id);
    }
    let mut taken = Vec::new();
    while let acquisition::Claimed::Job(claim) = acquisition::claim(pool).await? {
        taken.push(claim.snapshot.track_id);
    }
    // The first member's own request counts as a turn, so the others' imports start first.
    let order = [7, 4, 6, 1, 5, 2, 3, 0].map(|index: usize| expected[index].clone());
    ensure!(taken == order, "unexpected order");

    // Retrying everything starts the failed songs over without holding up new requests.
    sqlx::query("update tracks set stage='failed'").execute(pool).await?;
    sqlx::query("update acquisition_jobs set state='failed',lease_token=null,lease_expires_at=null")
        .execute(pool)
        .await?;
    let mut tx = pool.begin().await?;
    ensure!(acquisition::requeue_failed_in(&mut tx, false).await? == 0);
    ensure!(acquisition::requeue_failed_in(&mut tx, true).await? == 8);
    tx.rollback().await?;

    // Importing a song asked for by itself leaves it ahead; asking for an imported one moves it up.
    for (start, then, bulk) in [(false, true, false), (true, false, false), (true, true, true)] {
        let id = track(pool, &first).await?;
        let mut tx = pool.begin().await?;
        for batch in [start, then] {
            if batch {
                acquisition::enqueue_bulk_in(&mut tx, &id, &first).await?;
            } else {
                acquisition::enqueue_in(&mut tx, &id, &first).await?;
            }
        }
        let stored: bool =
            sqlx::query_scalar("select bulk from acquisition_jobs where track_id=$1::uuid")
                .bind(&id)
                .fetch_one(&mut *tx)
                .await?;
        ensure!(stored == bulk);
        tx.rollback().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires ACQUISITION_TEST_PG_PASSWORD_FILE on authenticated native PG18"]
async fn isolated_fair_turns() -> Result<()> {
    let (admin, pool, db) = isolated_database().await?;
    let result = exercise_turns(&pool).await;
    pool.close().await;
    sqlx::query(&format!("drop database \"{db}\" with (force)"))
        .execute(&admin)
        .await?;
    result
}

/// Songs an import left without a cover, or on a compilation, get those of their album.
async fn exercise_covers(pool: &PgPool, dir: &TestDir, ffmpeg: &Path, ffprobe: &Path) -> Result<()> {
    use acquisition::covers::Looked;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let member = user(pool, "covers@example.invalid", "active").await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let row = |video: &str, album: &str, cover: &str| json!({
        "source": "ytmusic", "kind": "song", "provider_id": video, "video_id": video, "audio_verified": true,
        "music_video_type": "MUSIC_VIDEO_TYPE_ATV", "title": "Fixture Song", "artist": "Fixture Artist", "album": album,
        "duration_seconds": 3, "artist_ids": ["UC0000000000000000000000"], "thumbnail_url": format!("https://covers.example/{cover}")
    });
    let page = json!({"has_more": false, "results": [row("covers_0001", "Fixture Album", "own"), row("covers_0009", "Real Album", "real")]}).to_string();
    let down = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let off = down.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = [0; 4096];
            let _ = socket.read(&mut request).await;
            let status = if off.load(std::sync::atomic::Ordering::SeqCst) { "503 Service Unavailable" } else { "200 OK" };
            let _ = socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len()).as_bytes()).await;
        }
    });
    let worker = Worker::new(WorkerConfig {
        lidarr: None,
        songs: None,
        acquired_root: dir.0.join("acquired"),
        original_root: Some(dir.0.join("original")),
        tools: AudioTools { ffmpeg: ffmpeg.to_owned(), ffprobe: ffprobe.to_owned() },
        limits: AudioLimits {
            max_input_bytes: 64 * 1024 * 1024,
            max_pcm_bytes: 64 * 1024 * 1024,
            max_probe_bytes: 256 * 1024,
            max_stderr_bytes: 1024 * 1024,
            max_duration: Duration::from_secs(60),
            timeout: Duration::from_secs(30),
        },
        max_attempts: 1,
        redis_url: None,
        require_library_index: false,
        catalog_url: Some(origin),
        music_videos: false,
    })?;
    let import: String = sqlx::query_scalar("INSERT INTO spotify_imports(user_id,status,created_at) VALUES($1::uuid,'done',now()-interval '1 hour') RETURNING id::text")
        .bind(&member).fetch_one(pool).await?;
    let list: String = sqlx::query_scalar("INSERT INTO spotify_import_sources(import_id,kind,provider_id,title) VALUES($1::uuid,'playlist','list','List') RETURNING id::text")
        .bind(&import).fetch_one(pool).await?;
    let song = |video: &'static str, wanted: Option<&'static str>, cover: Option<&'static str>, place: i32| {
        let (member, import, list) = (member.clone(), import.clone(), list.clone());
        async move {
            let id = youtube_track(pool, &member, video, true).await?;
            sqlx::query("UPDATE tracks SET stage='ready',file_path='/nowhere/'||id||'.opus',artwork_url=$2 WHERE id=$1::uuid").bind(&id).bind(cover).execute(pool).await?;
            if let Some(album) = wanted {
                sqlx::query("INSERT INTO spotify_import_items(import_id,source_id,position,kind,title,artists,album,duration_ms,status,track_id)
                     VALUES($1::uuid,$2::uuid,$3,'song','Fixture Song','[\"Fixture Artist\"]',$4,3000,'imported',$5::uuid)")
                    .bind(import).bind(list).bind(place).bind(album).bind(&id).execute(pool).await?;
            }
            Ok::<_, anyhow::Error>(id)
        }
    };
    let seen = |id: String| async move {
        Ok::<(Option<String>, Option<String>, Option<String>, bool), anyhow::Error>(sqlx::query_as(
            "SELECT t.album,t.artwork_url,j.source_snapshot->>'album',t.cover_checked_at IS NOT NULL FROM tracks t JOIN acquisition_jobs j ON j.track_id=t.id WHERE t.id=$1::uuid",
        ).bind(id).fetch_one(pool).await?)
    };
    let s = |text: &str| Some(text.to_owned());
    // Nothing was said about a song whose cover couldn't be asked for.
    let plain = song("covers_0001", None, None, 0).await?;
    down.store(true, std::sync::atomic::Ordering::SeqCst);
    ensure!(worker.cover_one(pool).await? == Looked::Unavailable);
    ensure!(seen(plain.clone()).await? == (s("Fixture Album"), None, s("Fixture Album"), false));
    down.store(false, std::sync::atomic::Ordering::SeqCst);
    ensure!(worker.cover_one(pool).await? == Looked::Asked);
    ensure!(seen(plain).await? == (s("Fixture Album"), s("https://covers.example/own"), s("Fixture Album"), true));
    // The album the import named, with its cover, replaces the compilation's.
    let moved = song("covers_0002", Some("Real Album"), Some("https://covers.example/hits"), 1).await?;
    ensure!(worker.cover_one(pool).await? == Looked::Asked);
    ensure!(seen(moved).await? == (s("Real Album"), s("https://covers.example/real"), s("Real Album"), true));
    // One the catalog doesn't have leaves the song as it is, and so does another edition of the same album.
    for (video, wanted, place, looked) in [("covers_0003", "Nowhere", 2, Looked::Asked), ("covers_0004", "Fixture Album (Deluxe)", 3, Looked::Known)] {
        let id = song(video, Some(wanted), Some("https://covers.example/mine"), place).await?;
        ensure!(worker.cover_one(pool).await? == looked, "{video}");
        ensure!(seen(id).await? == (s("Fixture Album"), s("https://covers.example/mine"), s("Fixture Album"), true), "{video}");
    }
    ensure!(worker.cover_one(pool).await? == Looked::Nothing);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires task-owned local PostgreSQL and trusted fixture audio tools"]
async fn isolated_covers() -> Result<()> {
    let ffmpeg = tool("ACQUISITION_TEST_FFMPEG")?;
    let ffprobe = tool("ACQUISITION_TEST_FFPROBE")?;
    let dir = TestDir::new()?;
    let (admin, pool, db) = isolated_database().await?;
    let result = exercise_covers(&pool, &dir, &ffmpeg, &ffprobe).await;
    pool.close().await;
    let drop_result = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)")).execute(&admin).await;
    admin.close().await;
    drop_result?;
    result
}
