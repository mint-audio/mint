#![cfg(target_os = "linux")]

use anyhow::{anyhow, ensure, Result};
use mint_plugin::{
    download::{self, AudioOffer, Container, Download, ProgressFn, Strategy},
    server::{DownloadProvider, Server},
};
use sqlx::{postgres::PgConnectOptions, postgres::PgPoolOptions, PgPool};
use std::{
    fs,
    os::unix::fs::{FileExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};
use url::Url;

const USER: &str = "10000000-0000-4000-8000-000000000001";
const ARTIST: &str = "10000000-0000-4000-8000-000000000002";
const ALBUM: &str = "20000000-0000-4000-8000-000000000001";
const RECORDING: &str = "30000000-0000-4000-8000-000000000001";
const TRACK: &str = "40000000-0000-4000-8000-000000000001";
const MISSING: &str = "40000000-0000-4000-8000-000000000002";
const PINNED: &str = "40000000-0000-4000-8000-000000000003";
const PLUGIN: &str = "40000000-0000-4000-8000-000000000005";
const OTHER: &str = "40000000-0000-4000-8000-000000000004";

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Result<Self> {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            ".acquisition-runtime-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        for name in ["source", "original", "acquired", "scratch"] {
            fs::create_dir(path.join(name))?;
        }
        fs::set_permissions(path.join("scratch"), fs::Permissions::from_mode(0o700))?;
        Ok(Self(path))
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None) | Err(_)) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn port() -> Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port())
}

async fn ready(process: &mut Process, port: u16) -> Result<()> {
    timeout(Duration::from_secs(15), async {
        loop {
            ensure!(process.0.try_wait()?.is_none(), "fixture process exited");
            if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                return Ok(());
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await?
}

struct Provider(tokio::task::JoinHandle<()>);
impl Drop for Provider {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn provider(path: &Path) -> Result<(Provider, String, Arc<AtomicUsize>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let path = path
        .to_str()
        .ok_or_else(|| anyhow!("fixture path"))?
        .to_owned();
    let size = fs::metadata(&path)?.len();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let path = path.clone();
            let counter = counter.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0; 2048];
                loop {
                    let Ok(Ok(n)) = timeout(Duration::from_secs(5), stream.read(&mut buf)).await
                    else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    request.extend_from_slice(&buf[..n]);
                    if request.len() > 16384 {
                        return;
                    }
                    if request.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&request);
                if !request
                    .lines()
                    .any(|line| line.eq_ignore_ascii_case("x-api-key: fixture-key"))
                {
                    return;
                }
                counter.fetch_add(1, Ordering::SeqCst);
                let body = if request.starts_with("GET /api/v1/artist?") {
                    format!(
                        r#"[{{"id":1,"foreignArtistId":"{ARTIST}","artistName":"Fixture Artist"}}]"#
                    )
                } else if request.starts_with("GET /api/v1/album?") {
                    format!(
                        r#"[{{"id":2,"foreignAlbumId":"{ALBUM}","title":"Fixture Album","artistId":1}}]"#
                    )
                } else if request.starts_with("GET /api/v1/track?") {
                    format!(
                        r#"[{{"foreignRecordingId":"{RECORDING}","title":"Fixture Song","artistId":1,"albumId":2,"duration":3000,"hasFile":true,"trackFileId":3}}]"#
                    )
                } else if request.starts_with("GET /api/v1/trackfile/3 ") {
                    format!(r#"{{"path":"{path}","size":{size}}}"#)
                } else {
                    "{}".into()
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(), body
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    Ok((Provider(task), format!("http://{address}"), calls))
}

fn synthesize(ffmpeg: &str, dir: &TestDir) -> Result<PathBuf> {
    let source = dir.0.join("source/song.flac");
    let output = Command::new(ffmpeg)
        .env_clear()
        .env("TMPDIR", dir.0.join("scratch"))
        .args([
            "-nostdin",
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=3",
        ])
        .args([
            "-metadata",
            "title=Fixture Song",
            "-metadata",
            "artist=Fixture Artist",
            "-metadata",
            "album=Fixture Album",
        ])
        .arg("-metadata")
        .arg(format!("MUSICBRAINZ_TRACKID={RECORDING}"))
        .arg("-metadata")
        .arg(format!("MUSICBRAINZ_RELEASEGROUPID={ALBUM}"))
        .arg("-metadata")
        .arg(format!("MUSICBRAINZ_ARTISTID={ARTIST}"))
        .args(["-c:a", "flac"])
        .arg(&source)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    ensure!(output.success(), "fixture audio generation failed");
    Ok(source)
}

/// Serves the same audio for every song.
struct Songs(Vec<u8>);
impl DownloadProvider for Songs {
    async fn resolve_audio(&self, _: &str) -> Result<AudioOffer, download::Error> {
        Err(download::Error::Transport)
    }
    async fn download(
        &self,
        _: &str,
        file: &fs::File,
        _: Option<ProgressFn>,
    ) -> Result<Download, download::Error> {
        file.write_all_at(&self.0, 0).map_err(|_| download::Error::Io)?;
        Ok(Download {
            bytes: self.0.len() as u64,
            strategy: Strategy::Native,
            client: "fixture".into(),
            itag: None,
            container: Some(Container::Mp4),
            elapsed: Duration::ZERO,
        })
    }
    async fn download_video(&self, _: &str, _: &fs::File, _: &fs::File) -> Result<(), download::Error> {
        Err(download::Error::Transport)
    }
}

async fn stop(mintd: &mut Process) -> Result<()> {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    ensure!(unsafe { kill(mintd.0.id() as i32, 15) } == 0);
    timeout(Duration::from_secs(30), async {
        loop {
            if let Some(status) = mintd.0.try_wait()? {
                ensure!(status.success(), "acquisition supervisor did not drain");
                return Ok::<(), anyhow::Error>(());
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await?
}

async fn exercise(pool: &PgPool, database: &str, dir: &TestDir) -> Result<()> {
    let ffmpeg = std::env::var("ACQUISITION_TEST_FFMPEG")?;
    let ffprobe = std::env::var("ACQUISITION_TEST_FFPROBE")?;
    let source = synthesize(&ffmpeg, dir)?;
    let source_before = fs::read(&source)?;
    let (_provider, provider_url, calls) = provider(&source).await?;
    sqlx::query("INSERT INTO users(id,email,name,password_hash,role,status,approved_at) VALUES($1::uuid,'runtime@example.test','Fixture','unused','admin','active',now())")
        .bind(USER).execute(pool).await?;
    for (id, artist_id, video, origin) in [
        (TRACK, Some(ARTIST), None, "request"),
        (MISSING, None, None, "request"),
        (PINNED, Some(ARTIST), Some("pinned-source"), "request"),
        (OTHER, Some(ARTIST), None, "youtube"),
    ] {
        sqlx::query("INSERT INTO tracks(id,title,artist,album,duration_sec,mb_recording_id,mb_release_group_id,mb_artist_id,youtube_video_id,stage) VALUES($1::uuid,'Fixture Song','Fixture Artist','Fixture Album',3,$2,$3,$4,$5,'queued')")
            .bind(id).bind(RECORDING).bind(ALBUM).bind(artist_id).bind(video).execute(pool).await?;
        sqlx::query(
            "INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1::uuid,$2::uuid,$3)",
        )
        .bind(USER)
        .bind(id)
        .bind(origin)
        .execute(pool)
        .await?;
    }
    let redis_port = port()?;
    let media_port = port()?;
    let mut redis = Process(
        Command::new(std::env::var("ACQUISITION_TEST_REDIS")?)
            .args([
                "--bind",
                "127.0.0.1",
                "--port",
                &redis_port.to_string(),
                "--save",
                "",
                "--appendonly",
                "no",
                "--dir",
            ])
            .arg(&dir.0)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    ready(&mut redis, redis_port).await?;
    let mut media = Process(
        Command::new(std::env::var("ACQUISITION_TEST_MEDIA")?)
            .env_clear()
            .env("TMPDIR", dir.0.join("scratch"))
            .env("MUSIC_DIR", dir.0.join("original"))
            .env("MEDIA_ACQUIRED_DIR", dir.0.join("acquired"))
            .env("MEDIA_GRPC_LISTEN", format!("127.0.0.1:{media_port}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    ready(&mut media, media_port).await?;
    let mintd = |settings: &[(&str, &std::ffi::OsStr)]| -> Result<Process> {
        Ok(Process(
            Command::new(env!("CARGO_BIN_EXE_mintd-rs"))
                .env_clear()
                .env("TMPDIR", dir.0.join("scratch"))
                .env("MINTD_ROLES", "index,acquisition")
                .env("MINT_DATABASE_URL", database)
                .env("REDIS_URL", format!("redis://127.0.0.1:{redis_port}/"))
                .env("MEDIA_GRPC_URL", format!("http://127.0.0.1:{media_port}"))
                .env("EXISTING_MUSIC_DIR", dir.0.join("original"))
                .env("MUSIC_DIR", dir.0.join("acquired"))
                .env("ANALYSIS_CACHE_DIR", dir.0.join("scratch"))
                .env("FFMPEG_PATH", &ffmpeg)
                .env("FFPROBE_PATH", &ffprobe)
                .env("MINT_ACQUISITION_AUTHORIZED", "true")
                .envs(settings.iter().copied())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        ))
    };
    let mut lidarr = mintd(&[
        ("MINT_ACQUISITION_SOURCE", "lidarr".as_ref()),
        ("MINT_ACQUISITION_LIDARR_URL", provider_url.as_ref()),
        ("MINT_ACQUISITION_LIDARR_API_KEY", "fixture-key".as_ref()),
        ("MINT_ACQUISITION_LIDARR_ROOT", dir.0.join("source").as_ref()),
    ])?;
    timeout(Duration::from_secs(40), async {
        loop {
            ensure!(lidarr.0.try_wait()?.is_none(), "acquisition supervisor exited");
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tracks WHERE (id=$1::uuid AND stage='ready') OR (id IN ($2::uuid,$3::uuid) AND stage='failed')")
                .bind(TRACK).bind(MISSING).bind(PINNED).fetch_one(pool).await?;
            if count == 3 { return Ok::<(), anyhow::Error>(()); }
            sleep(Duration::from_millis(100)).await;
        }
    }).await??;
    let path: String = sqlx::query_scalar("SELECT file_path FROM tracks WHERE id=$1::uuid")
        .bind(TRACK)
        .fetch_one(pool)
        .await?;
    ensure!(Path::new(&path).starts_with(dir.0.join("acquired")));
    ensure!(fs::read(path)? == source_before && fs::read(&source)? == source_before);
    let untouched: bool = sqlx::query_scalar("SELECT stage='queued' AND NOT EXISTS(SELECT 1 FROM acquisition_jobs WHERE track_id=$1::uuid) FROM tracks WHERE id=$1::uuid").bind(OTHER).fetch_one(pool).await?;
    ensure!(untouched, "non-request membership was admitted");
    let failures: Vec<String> =
        sqlx::query_scalar("SELECT error FROM tracks WHERE id IN ($1::uuid,$2::uuid) ORDER BY id")
            .bind(MISSING)
            .bind(PINNED)
            .fetch_all(pool)
            .await?;
    ensure!(failures[0].contains("verified") && failures[1].contains("pinned"));
    ensure!(
        calls.load(Ordering::SeqCst) == 4,
        "unexpected provider access"
    );
    stop(&mut lidarr).await?;

    // The same server with a plugin that downloads, found through the launcher's list.
    let song = dir.0.join("source/song.m4a");
    ensure!(Command::new(&ffmpeg)
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=3"])
        .args(["-c:a", "aac"])
        .arg(&song)
        .status()?
        .success());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let plugin = Server::new("songs", "Songs", "1", "plugin-token".into())
        .downloads(Songs(fs::read(&song)?), dir.0.join("scratch"))?;
    let _plugin = Provider(tokio::spawn(async move {
        let _ = plugin.serve(listener).await;
    }));
    let list = dir.0.join("plugins.json");
    fs::write(
        &list,
        format!(r#"[{{"id":"songs","name":"Songs","url":"{url}","token":"plugin-token","does":["download"]}}]"#),
    )?;
    sqlx::query("INSERT INTO tracks(id,title,artist,duration_sec,youtube_video_id,source,catalog_song_key,stage) VALUES($1::uuid,'Fixture Song','Fixture Artist',3,'fixture_001','cobalt','ytmusic:global:song:fixture_001','queued')")
        .bind(PLUGIN).execute(pool).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1::uuid,$2::uuid,'request')")
        .bind(USER).bind(PLUGIN).execute(pool).await?;
    let mut tx = pool.begin().await?;
    mint_pipeline_index::acquisition::enqueue_in(&mut tx, PLUGIN, USER).await?;
    sqlx::query(r#"UPDATE acquisition_jobs SET source_snapshot='{"version":1,"provider":"ytmusic","video_id":"fixture_001","music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":3,"title":"Fixture Song","artist":"Fixture Artist","album":null,"artist_ids":["UC0000000000000000000000"]}' WHERE track_id=$1::uuid"#)
        .bind(PLUGIN).execute(&mut *tx).await?;
    tx.commit().await?;
    let mut native = mintd(&[
        ("MINT_ACQUISITION_SOURCE", "native".as_ref()),
        ("MINT_ACQUISITION_SCRATCH_DIR", dir.0.join("scratch").as_ref()),
        ("MINT_LOCAL_PLUGINS", list.as_ref()),
    ])?;
    timeout(Duration::from_secs(40), async {
        loop {
            ensure!(native.0.try_wait()?.is_none(), "acquisition supervisor exited");
            let (stage, error): (String, Option<String>) = sqlx::query_as("SELECT stage::text,error FROM tracks WHERE id=$1::uuid")
                .bind(PLUGIN).fetch_one(pool).await?;
            ensure!(stage != "failed", "{error:?}");
            if stage == "ready" { return Ok::<(), anyhow::Error>(()); }
            sleep(Duration::from_millis(100)).await;
        }
    }).await??;
    stop(&mut native).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires task-owned PostgreSQL, Redis, media and audio tools"]
async fn isolated_supervised_acquisition() -> Result<()> {
    let password = fs::read_to_string(
        std::env::var_os("ACQUISITION_TEST_PG_PASSWORD_FILE")
            .ok_or_else(|| anyhow!("missing test password file"))?,
    )?;
    let options = PgConnectOptions::new_without_pgpass()
        .host("127.0.0.1")
        .port(55439)
        .username("ubuntu")
        .password(password.trim_end())
        .database("postgres");
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_acq_runtime_{}_{nonce}", std::process::id());
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        let pool = PgPoolOptions::new()
            .max_connections(3)
            .connect_with(options.database(&db))
            .await?;
        let result: Result<()> = async {
            let dir = TestDir::new()?;
            mint_bootstrap::migrate(&pool).await?;
            let mut url = Url::parse(&format!("postgres://ubuntu@127.0.0.1:55439/{db}"))?;
            url.set_password(Some(password.trim_end()))
                .map_err(|_| anyhow!("invalid test password"))?;
            exercise(&pool, url.as_str(), &dir).await
        }
        .await;
        pool.close().await;
        result
    }
    .await;
    sqlx::query(&format!("DROP DATABASE \"{db}\""))
        .execute(&admin)
        .await?;
    admin.close().await;
    result
}
