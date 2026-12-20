#![cfg(target_os = "linux")]

use std::{
    fs::{self, DirBuilder, File},
    io::{BufRead, BufReader},
    net::SocketAddr,
    os::{
        fd::AsRawFd,
        unix::fs::{symlink, DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use mint_analysis_lease::{
    decoder::{Limits, Tools},
    BackfillMode, Coordinator, ValidatedAnalysis,
};
use mint_pipeline_index::{
    analysis_media::{AnalysisMedia, MediaRoots, MAX_ORIGINAL_BYTES},
    analysis_worker::{self, WorkerConfig, WorkerHandle},
    proto::analysis_media_client::AnalysisMediaClient,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    PgPool, Row,
};
use tokio::time::{sleep, timeout};

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let name = format!(
            "tw-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(name);
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn child(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        for name in ["indexed", "acquired"] {
            let _ = fs::set_permissions(self.0.join(name), fs::Permissions::from_mode(0o700));
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ChildGuard {
    child: Child,
    postgres: bool,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.postgres {
            // This PID is the private postmaster started by this fixture.
            unsafe {
                libc::kill(self.child.id() as i32, libc::SIGINT);
            }
            for _ in 0..100 {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn required_path(name: &str) -> PathBuf {
    let path = PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("set {name}")));
    assert!(path.is_absolute(), "{name} must be absolute");
    path
}

async fn start_postgres(dir: &TestDir) -> (ChildGuard, PgPool, PgPool, String) {
    let bin = required_path("PIPELINE_WORKER_TEST_PG_BIN_DIR");
    let lib = required_path("PIPELINE_WORKER_TEST_PG_LIB_DIR");
    let share = required_path("PIPELINE_WORKER_TEST_PG_SHARE_DIR");
    let data = dir.0.join("pgdata");
    let socket = dir.child("s");
    let scratch = dir.child("pgtemp");
    let status = Command::new(bin.join("initdb"))
        .env_clear()
        .env("LD_LIBRARY_PATH", &lib)
        .env("PATH", &bin)
        .env("TMPDIR", &scratch)
        .env("LC_ALL", "C")
        .args(["-D"])
        .arg(&data)
        .args(["-L"])
        .arg(&share)
        .args([
            "--username=fixture",
            "--auth-local=trust",
            "--auth-host=reject",
            "--encoding=UTF8",
            "--no-sync",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("start isolated initdb");
    assert!(status.success(), "isolated initdb failed");
    let child = Command::new(bin.join("postgres"))
        .env_clear()
        .env("LD_LIBRARY_PATH", &lib)
        .env("TMPDIR", &scratch)
        .env("LC_ALL", "C")
        .arg("-D")
        .arg(&data)
        .args(["-c", "listen_addresses=", "-c"])
        .arg(format!("unix_socket_directories={}", socket.display()))
        .args([
            "-c",
            "unix_socket_permissions=0700",
            "-c",
            "port=5432",
            "-c",
            "fsync=off",
            "-c",
            "synchronous_commit=off",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start isolated postgres");
    let mut process = ChildGuard {
        child,
        postgres: true,
    };
    let options = PgConnectOptions::new()
        .socket(&socket)
        .port(5432)
        .username("fixture")
        .database("postgres");
    let admin = timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                process.child.try_wait().unwrap().is_none(),
                "isolated postgres exited"
            );
            if let Ok(pool) = PgPoolOptions::new()
                .max_connections(1)
                .acquire_timeout(Duration::from_millis(300))
                .connect_with(options.clone())
                .await
            {
                break pool;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("isolated postgres did not become ready");
    let database = format!(
        "analysis_worker_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    sqlx::query(&format!(
        "create database \"{database}\" template template0"
    ))
    .execute(&admin)
    .await
    .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(20)
        .connect_with(options.database(&database))
        .await
        .unwrap();
    mint_bootstrap::migrate(&pool)
        .await
        .expect("apply application migrations");
    (process, admin, pool, database)
}

fn start_media(binary: &Path, indexed: &Path, acquired: &Path) -> (ChildGuard, String) {
    let child = Command::new(binary)
        .env_clear()
        .env("MUSIC_DIR", indexed)
        .env("MEDIA_ACQUIRED_DIR", acquired)
        .env("MEDIA_GRPC_LISTEN", "127.0.0.1:0")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start isolated media service");
    let mut process = ChildGuard {
        child,
        postgres: false,
    };
    let stdout = process.child.stdout.take().unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
        let _ = sender.send(result);
    });
    let line = receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("isolated media did not become ready")
        .expect("read isolated media readiness");
    let address: SocketAddr = line
        .trim()
        .strip_prefix("mint-media listening on ")
        .expect("invalid isolated media readiness")
        .parse()
        .unwrap();
    assert!(address.ip().is_loopback());
    (process, format!("http://{address}"))
}

fn wav(seconds: usize, frequency: f64) -> Vec<u8> {
    const SAMPLE_RATE: usize = 16_000;
    let samples = seconds * SAMPLE_RATE;
    let size = (samples * 2) as u32;
    let mut data = Vec::with_capacity(44 + size as usize);
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&(36 + size).to_le_bytes());
    data.extend_from_slice(b"WAVEfmt ");
    data.extend_from_slice(&16u32.to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&(SAMPLE_RATE as u32).to_le_bytes());
    data.extend_from_slice(&((SAMPLE_RATE * 2) as u32).to_le_bytes());
    data.extend_from_slice(&2u16.to_le_bytes());
    data.extend_from_slice(&16u16.to_le_bytes());
    data.extend_from_slice(b"data");
    data.extend_from_slice(&size.to_le_bytes());
    for sample in 0..samples {
        let phase = sample as f64 * frequency * std::f64::consts::TAU / SAMPLE_RATE as f64;
        let value = (phase.sin() * 12_000.0) as i16;
        data.extend_from_slice(&value.to_le_bytes());
    }
    data
}

fn set_mtime(file: &File, seconds: i64, nanos: i64) {
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: seconds,
            tv_nsec: nanos,
        },
    ];
    assert_eq!(
        unsafe { libc::futimens(file.as_raw_fd(), times.as_ptr()) },
        0
    );
}

fn readonly_file(path: &Path, contents: &[u8]) {
    fs::write(path, contents).unwrap();
    let file = File::open(path).unwrap();
    set_mtime(&file, 1_700_000_000, 123_456_789);
    fs::set_permissions(path, fs::Permissions::from_mode(0o400)).unwrap();
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

struct Gate {
    script: PathBuf,
    markers: PathBuf,
    release: PathBuf,
}

impl Gate {
    fn new(dir: &TestDir, name: &str, real_probe: &Path) -> Self {
        let folder = dir.child(name);
        let script = folder.join("ffprobe-gate");
        let markers = folder.join("started");
        let release = folder.join("release");
        let body = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$$\" >> {}\nwhile [ ! -e {} ]; do /bin/sleep 0.05; done\nexec {} \"$@\"\n",
            shell_quote(&markers),
            shell_quote(&release),
            shell_quote(real_probe)
        );
        fs::write(&script, body).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            script,
            markers,
            release,
        }
    }

    async fn wait(&self, count: usize) -> bool {
        timeout(Duration::from_secs(20), async {
            loop {
                if fs::read_to_string(&self.markers)
                    .map(|s| s.lines().count() >= count)
                    .unwrap_or(false)
                {
                    break;
                }
                sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .is_ok()
    }

    fn open(&self) {
        fs::write(&self.release, b"release").unwrap();
    }

    fn assert_drained(&self) {
        for line in fs::read_to_string(&self.markers).unwrap().lines() {
            let pid: i32 = line.parse().unwrap();
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "decoder not reaped");
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ESRCH)
            );
        }
    }
}

fn config(
    roots: &MediaRoots,
    ffmpeg: &Path,
    ffprobe: &Path,
    parallel: usize,
    seconds: u64,
) -> WorkerConfig {
    WorkerConfig {
        roots: roots.clone(),
        tools: Tools {
            ffmpeg: ffmpeg.to_owned(),
            ffprobe: ffprobe.to_owned(),
        },
        limits: Limits {
            max_input_bytes: 4 * 1024 * 1024,
            max_pcm_bytes: 64 * 1024 * 1024,
            max_probe_bytes: 1024 * 1024,
            max_stderr_bytes: 1024 * 1024,
            max_duration: Duration::from_secs(120),
            timeout: Duration::from_secs(seconds),
        },
        max_parallel: parallel,
        force_remote_only: false,
        models: None,
    }
}

fn controls(paused: bool, mode: &str, concurrency: usize) -> Value {
    json!({
        "enabled": true, "paused": paused, "executionMode": mode,
        "concurrency": concurrency, "maxDurationSec": 120, "timeoutSec": 60,
        "intervalSec": 5, "startHourUtc": 0, "endHourUtc": 24
    })
}

async fn set_controls(pool: &PgPool, value: Value) {
    sqlx::query("insert into analysis_settings (id,controls) values ('global',$1) on conflict (id) do update set controls=excluded.controls")
        .bind(sqlx::types::Json(value))
        .execute(pool)
        .await
        .unwrap();
}

async fn clean(pool: &PgPool) {
    sqlx::raw_sql(
        "delete from tracks; delete from analysis_workers; delete from analysis_backfills; delete from analysis_settings;",
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn track(
    pool: &PgPool,
    selected: Option<&str>,
    fallback: Option<&str>,
    prior: Option<&Value>,
) -> String {
    let id: String = sqlx::query_scalar("insert into tracks (title,artist,stage,file_path,existing_file_path) values ('Synthetic','Fixture','ready',$1,$2) returning id::text")
        .bind(selected).bind(fallback).fetch_one(pool).await.unwrap();
    let previous = prior.cloned().map(sqlx::types::Json);
    sqlx::query("insert into track_analysis (track_id,version,status,result) values ($1::uuid,2,'pending',$2)")
        .bind(&id).bind(previous).execute(pool).await.unwrap();
    id
}

struct State {
    status: String,
    result: Option<Value>,
    error: Option<String>,
}

async fn state(pool: &PgPool, id: &str) -> State {
    let row = sqlx::query("select status,result,error from track_analysis where track_id=$1::uuid")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    State {
        status: row.get("status"),
        result: row.get("result"),
        error: row.get("error"),
    }
}

async fn wait_state(pool: &PgPool, id: &str, expected: &str) -> State {
    timeout(Duration::from_secs(90), async {
        loop {
            let state = state(pool, id).await;
            if state.status == expected {
                break state;
            }
            assert!(
                state.status != "failed" || expected == "failed",
                "worker unexpectedly failed: {:?}",
                state.error
            );
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("analysis did not reach {expected}"))
}

async fn wait_count(pool: &PgPool, query: &str, count: i64) {
    timeout(Duration::from_secs(20), async {
        loop {
            let actual: i64 = sqlx::query_scalar(query).fetch_one(pool).await.unwrap();
            if actual == count {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("isolated worker count did not reach expected value");
}

async fn start(pool: &PgPool, media: &AnalysisMedia, config: &WorkerConfig) -> WorkerHandle {
    analysis_worker::start(pool.clone(), media.clone(), config.clone())
        .await
        .expect("start isolated analysis scheduler")
}

fn assert_prior(state: &State, prior: &Value) {
    assert_eq!(state.result.as_ref(), Some(prior));
}

fn assert_measurements(result: Value, bytes: &[u8], original: &Path) {
    let validated = ValidatedAnalysis::from_json_str(&result.to_string()).unwrap();
    assert_eq!(validated.version(), 2);
    assert_eq!(result["algorithm"], "mint-dsp-v2");
    assert_eq!(
        result["fingerprint"]["sha256"],
        format!("{:x}", Sha256::digest(bytes))
    );
    assert_eq!(
        result["fingerprint"]["bytes"].as_u64(),
        Some(bytes.len() as u64)
    );
    let stat = fs::metadata(original).unwrap();
    let mtime_ms = stat.mtime() as f64 * 1000.0 + stat.mtime_nsec() as f64 / 1_000_000.0;
    assert_eq!(result["fingerprint"]["mtimeMs"].as_f64(), Some(mtime_ms));
    assert!(result["energy"]["rms"].as_f64().unwrap() > 0.0);
    assert!(!result["waveform"].as_array().unwrap().is_empty());
    assert!(result["durationSec"].as_f64().unwrap() > 1.0);
}

async fn wait_for_gate(gate: &Gate, count: usize, pool: &PgPool, worker: &mut WorkerHandle) {
    if gate.wait(count).await {
        return;
    }
    let jobs: Value = sqlx::query_scalar(
        "select coalesce(jsonb_agg(jsonb_build_object('status',status,'error',error)), '[]'::jsonb) from track_analysis",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let workers: Value = sqlx::query_scalar(
        "select coalesce(jsonb_agg(jsonb_build_object('mode',mode,'error',error,'activeTrackId',active_track_id)), '[]'::jsonb) from analysis_workers",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    worker.request_stop();
    let report = timeout(Duration::from_secs(15), worker.wait()).await;
    panic!(
        "decoder did not reach fixture gate; jobs={jobs}; workers={workers}; shutdown={report:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "requires explicitly supplied private media, ffmpeg, ffprobe and PostgreSQL test binaries"]
async fn isolated_real_worker() {
    let media_binary = required_path("PIPELINE_TEST_MEDIA_BINARY");
    let ffmpeg = required_path("PIPELINE_TEST_FFMPEG_BINARY");
    let ffprobe = required_path("PIPELINE_TEST_FFPROBE_BINARY");
    let dir = TestDir::new();
    let indexed = dir.child("indexed");
    let acquired = dir.child("acquired");
    let scratch = dir.child("scratch");
    let indexed_audio = wav(6, 440.0);
    let acquired_audio = wav(6, 523.25);
    let source = indexed.join("indexed.wav");
    let other = acquired.join("acquired.wav");
    let changing = indexed.join("changing.wav");
    let replaced = indexed.join("replaced.wav");
    let replacement = indexed.join("replacement.wav");
    readonly_file(&source, &indexed_audio);
    readonly_file(&other, &acquired_audio);
    readonly_file(&changing, &indexed_audio);
    readonly_file(&replaced, &indexed_audio);
    readonly_file(&replacement, &acquired_audio);
    readonly_file(&dir.0.join("outside.wav"), &indexed_audio);
    symlink("../outside.wav", indexed.join("escape.wav")).unwrap();
    fs::set_permissions(&indexed, fs::Permissions::from_mode(0o500)).unwrap();
    fs::set_permissions(&acquired, fs::Permissions::from_mode(0o500)).unwrap();
    let (_postgres, admin, pool, database) = start_postgres(&dir).await;
    let (_server, address) = start_media(&media_binary, &indexed, &acquired);
    let grpc = timeout(
        Duration::from_secs(5),
        AnalysisMediaClient::connect(address),
    )
    .await
    .unwrap()
    .unwrap();
    let media = AnalysisMedia::new(grpc, &scratch, 4 * 1024 * 1024, 1).unwrap();
    let roots = MediaRoots::new(&indexed, Some(&acquired)).unwrap();

    // Two real engines may run, a third waits, and the session owner is exclusive.
    set_controls(&pool, controls(false, "hybrid", 2)).await;
    let first = track(&pool, Some(source.to_str().unwrap()), None, None).await;
    let second = track(&pool, None, Some(other.to_str().unwrap()), None).await;
    let third = track(&pool, Some(source.to_str().unwrap()), None, None).await;
    let gate = Gate::new(&dir, "success-gate", &ffprobe);
    let cfg = config(&roots, &ffmpeg, &gate.script, 2, 60);
    let mut worker = start(&pool, &media, &cfg).await;
    assert!(
        analysis_worker::start(pool.clone(), media.clone(), cfg.clone())
            .await
            .is_err()
    );
    assert!(timeout(Duration::from_millis(30), worker.wait())
        .await
        .is_err());
    wait_for_gate(&gate, 2, &pool, &mut worker).await;
    wait_count(
        &pool,
        "select count(*) from track_analysis where status='running'",
        2,
    )
    .await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from track_analysis where status='pending'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "select count(*) from analysis_workers where mode='local' and active_track_id is not null"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        2
    );
    sleep(Duration::from_secs(2)).await;
    gate.open();
    let a = wait_state(&pool, &first, "complete").await;
    let b = wait_state(&pool, &second, "complete").await;
    let c = wait_state(&pool, &third, "complete").await;
    let prior = a.result.unwrap();
    assert_measurements(prior.clone(), &indexed_audio, &source);
    assert_measurements(b.result.unwrap(), &acquired_audio, &other);
    assert_measurements(c.result.unwrap(), &indexed_audio, &source);
    let report = worker.shutdown().await.unwrap();
    assert_eq!(report.completed, 3);
    assert_eq!(report.failed, 0);
    assert_eq!(fs::read(&source).unwrap(), indexed_audio);
    assert_eq!(fs::read(&other).unwrap(), acquired_audio);
    assert_eq!(fs::metadata(&source).unwrap().mode() & 0o777, 0o400);
    assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);

    // Backfill advances while paused, but no lease is started.
    clean(&pool).await;
    set_controls(&pool, controls(true, "hybrid", 1)).await;
    let unqueued: String = sqlx::query_scalar("insert into tracks (title,artist,stage,file_path) values ('Backfill','Fixture','ready',$1) returning id::text")
        .bind(source.to_str().unwrap()).fetch_one(&pool).await.unwrap();
    sleep(Duration::from_millis(20)).await;
    Coordinator::new(pool.clone(), false)
        .start_backfill(BackfillMode::Missing, None)
        .await
        .unwrap()
        .unwrap();
    let cfg = config(&roots, &ffmpeg, &ffprobe, 1, 60);
    let worker = start(&pool, &media, &cfg).await;
    wait_count(
        &pool,
        "select count(*) from analysis_backfills where status='queued'",
        1,
    )
    .await;
    wait_state(&pool, &unqueued, "pending").await;
    assert_eq!(worker.shutdown().await.unwrap().completed, 0);

    // Invalid selected paths never fall back, and the media service denies symlinks.
    clean(&pool).await;
    set_controls(&pool, controls(false, "hybrid", 2)).await;
    let invalid = format!("{}/../outside.wav", indexed.display());
    let bad = track(
        &pool,
        Some(&invalid),
        Some(source.to_str().unwrap()),
        Some(&prior),
    )
    .await;
    let link = track(
        &pool,
        Some(indexed.join("escape.wav").to_str().unwrap()),
        None,
        Some(&prior),
    )
    .await;
    let cfg = config(&roots, &ffmpeg, &ffprobe, 2, 60);
    let worker = start(&pool, &media, &cfg).await;
    for id in [&bad, &link] {
        let failure = wait_state(&pool, id, "failed").await;
        assert_prior(&failure, &prior);
        let error = failure.error.unwrap();
        assert!(!error.contains(dir.0.to_str().unwrap()));
    }
    assert_eq!(worker.shutdown().await.unwrap().failed, 2);

    // An mtime change after download is rejected after real decoding.
    clean(&pool).await;
    set_controls(&pool, controls(false, "hybrid", 1)).await;
    let id = track(&pool, Some(changing.to_str().unwrap()), None, Some(&prior)).await;
    let gate = Gate::new(&dir, "changed-source-gate", &ffprobe);
    let cfg = config(&roots, &ffmpeg, &gate.script, 1, 60);
    let worker = start(&pool, &media, &cfg).await;
    assert!(gate.wait(1).await, "decoder did not reach fixture gate");
    set_mtime(&File::open(&changing).unwrap(), 1_700_000_001, 123_456_789);
    gate.open();
    let failure = wait_state(&pool, &id, "failed").await;
    assert_prior(&failure, &prior);
    assert_eq!(
        failure.error.as_deref(),
        Some("Analysis source unavailable or changed")
    );
    assert_eq!(worker.shutdown().await.unwrap().failed, 1);
    assert_eq!(fs::read(&changing).unwrap(), indexed_audio);

    // Same-size, same-mtime replacement must not commit the downloaded result.
    clean(&pool).await;
    set_controls(&pool, controls(false, "hybrid", 1)).await;
    let id = track(&pool, Some(replaced.to_str().unwrap()), None, Some(&prior)).await;
    let gate = Gate::new(&dir, "replaced-source-gate", &ffprobe);
    let cfg = config(&roots, &ffmpeg, &gate.script, 1, 60);
    let worker = start(&pool, &media, &cfg).await;
    assert!(gate.wait(1).await, "decoder did not reach fixture gate");
    let original_stat = fs::metadata(&replaced).unwrap();
    fs::set_permissions(&indexed, fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(&replacement, &replaced).unwrap();
    fs::set_permissions(&indexed, fs::Permissions::from_mode(0o500)).unwrap();
    let replacement_stat = fs::metadata(&replaced).unwrap();
    assert_eq!(replacement_stat.len(), original_stat.len());
    assert_eq!(replacement_stat.mtime(), original_stat.mtime());
    assert_eq!(replacement_stat.mtime_nsec(), original_stat.mtime_nsec());
    assert_ne!(replacement_stat.ino(), original_stat.ino());
    gate.open();
    let failure = wait_state(&pool, &id, "failed").await;
    assert_prior(&failure, &prior);
    assert_eq!(
        failure.error.as_deref(),
        Some("Analysis source unavailable or changed")
    );
    assert_eq!(worker.shutdown().await.unwrap().failed, 1);
    assert_eq!(fs::read(&replaced).unwrap(), acquired_audio);
    gate.assert_drained();

    // Runtime pause, remote-only mode, path changes, cancellation and stale
    // replacement all interrupt a real blocked decoder without publishing.
    for case in ["pause", "remote", "path", "cancel", "stale", "shutdown"] {
        clean(&pool).await;
        set_controls(&pool, controls(false, "hybrid", 1)).await;
        let id = track(&pool, Some(source.to_str().unwrap()), None, Some(&prior)).await;
        let pending = if case == "shutdown" {
            Some(track(&pool, Some(source.to_str().unwrap()), None, None).await)
        } else {
            None
        };
        let gate = Gate::new(&dir, &format!("{case}-gate"), &ffprobe);
        let cfg = config(&roots, &ffmpeg, &gate.script, 1, 60);
        let worker = start(&pool, &media, &cfg).await;
        assert!(gate.wait(1).await, "decoder did not reach fixture gate");
        let mut replacement_token = None;
        match case {
            "pause" => set_controls(&pool, controls(true, "hybrid", 1)).await,
            "remote" => set_controls(&pool, controls(false, "remote-only", 1)).await,
            "path" => {
                sqlx::query("update tracks set file_path=$1 where id=$2::uuid")
                    .bind(other.to_str().unwrap())
                    .bind(&id)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
            "cancel" => {
                Coordinator::new(pool.clone(), false)
                    .cancel(None)
                    .await
                    .unwrap();
            }
            "stale" => {
                replacement_token = Some(sqlx::query_scalar::<_, String>(
                    "update track_analysis set lease_id=gen_random_uuid() where track_id=$1::uuid returning lease_id::text",
                )
                .bind(&id)
                .fetch_one(&pool)
                .await
                .unwrap());
            }
            "shutdown" => {}
            _ => unreachable!(),
        }
        if case != "shutdown" {
            wait_count(
                &pool,
                "select count(*) from analysis_workers where mode='local' and active_track_id is not null",
                0,
            )
            .await;
        }
        let report = timeout(Duration::from_secs(15), worker.shutdown())
            .await
            .expect("worker did not drain")
            .unwrap();
        if matches!(case, "cancel" | "stale") {
            assert_eq!(report.discarded, 1, "{case}");
            assert_eq!(report.released, 0, "{case}");
        } else {
            assert_eq!(report.released, 1, "{case}");
        }
        let after = state(&pool, &id).await;
        assert_prior(&after, &prior);
        match case {
            "cancel" => assert_eq!(after.status, "cancelled"),
            "stale" => {
                assert_eq!(after.status, "running");
                let current_token: Option<String> = sqlx::query_scalar(
                    "select lease_id::text from track_analysis where track_id=$1::uuid",
                )
                .bind(&id)
                .fetch_one(&pool)
                .await
                .unwrap();
                assert_eq!(current_token, replacement_token);
            }
            _ => assert_eq!(after.status, "pending"),
        }
        if let Some(pending) = pending {
            assert_eq!(state(&pool, &pending).await.status, "pending");
            let attempts: i32 =
                sqlx::query_scalar("select attempts from track_analysis where track_id=$1::uuid")
                    .bind(pending)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(attempts, 0);
        }
        gate.assert_drained();
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);
    }

    // A configured total deadline kills and drains the real child and records failure.
    clean(&pool).await;
    set_controls(&pool, controls(false, "hybrid", 1)).await;
    let id = track(&pool, Some(source.to_str().unwrap()), None, Some(&prior)).await;
    let gate = Gate::new(&dir, "deadline-gate", &ffprobe);
    let cfg = config(&roots, &ffmpeg, &gate.script, 1, 3);
    let worker = start(&pool, &media, &cfg).await;
    assert!(gate.wait(1).await, "decoder did not reach fixture gate");
    let failed = wait_state(&pool, &id, "failed").await;
    assert_prior(&failed, &prior);
    assert_eq!(failed.error.as_deref(), Some("Analysis timed out"));
    assert_eq!(worker.shutdown().await.unwrap().failed, 1);
    gate.assert_drained();
    assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);

    // Reject invalid resource ceilings before opening a database connection.
    let mut invalid = config(&roots, &ffmpeg, &ffprobe, 1, 60);
    invalid.max_parallel = 5;
    assert!(analysis_worker::start(pool.clone(), media.clone(), invalid)
        .await
        .is_err());
    let mut invalid = config(&roots, &ffmpeg, &ffprobe, 1, 60);
    invalid.limits.max_input_bytes = MAX_ORIGINAL_BYTES + 1;
    assert!(analysis_worker::start(pool.clone(), media.clone(), invalid)
        .await
        .is_err());
    let mut invalid = config(&roots, &ffmpeg, &ffprobe, 1, 60);
    invalid.limits.max_input_bytes = 1024;
    assert!(analysis_worker::start(pool.clone(), media.clone(), invalid)
        .await
        .is_err());

    pool.close().await;
    sqlx::query(&format!("drop database \"{database}\""))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
