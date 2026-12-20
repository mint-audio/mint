//! Hands song downloads to opted-in volunteer workers. The core keeps the
//! acquisition lease, validates every byte a volunteer ships and falls back to
//! its own download whenever no volunteer takes, finishes or survives the job.
//!
//! Volunteers with a program of protocol 3 bring plugins and say beforehand what they have; their
//! tasks name a plugin and are fetched with [`fetch_from`]. Everything else is for older programs.

use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

use anyhow::{bail, Result};
use sqlx::{PgPool, Row};
use tokio::time::sleep;

use super::download::{DownloadedAudio, Songs};
use super::{database, db, stopped, Failure, Worker, HEARTBEAT};

/// A worker counts as online when it heartbeated this recently.
pub const ONLINE_SECONDS: i64 = 90;
/// An older program that can take a song asks for one every few seconds.
const ASKED_LATELY: Duration = Duration::from_secs(10);
/// Longest that Mint waits for somebody to take a song, whatever the settings say.
const PICKUP: Duration = Duration::from_secs(6);
/// A program tells every five seconds how far it is; after this long without a word it is gone.
const QUIET: Duration = Duration::from_secs(12);
const MAX_CLAIMED: Duration = Duration::from_secs(15 * 60);
const STALE_STAGED: Duration = Duration::from_secs(2 * 60 * 60);
const START: f32 = 0.1;
const END: f32 = 0.45;

#[derive(Clone, Debug)]
pub struct Settings {
    pub acquisition: bool,
    pub analysis: bool,
    pub pickup_seconds: i32,
}

pub async fn settings(pool: &PgPool) -> Result<Settings> {
    sqlx::query("insert into volunteer_settings(id) values('global') on conflict do nothing")
        .execute(pool)
        .await?;
    let row = sqlx::query(
        "select acquisition, analysis, pickup_seconds from volunteer_settings where id='global'",
    )
    .fetch_one(pool)
    .await?;
    Ok(Settings {
        acquisition: row.try_get("acquisition")?,
        analysis: row.try_get("analysis")?,
        pickup_seconds: row.try_get::<i32, _>("pickup_seconds")?.clamp(5, 120),
    })
}

fn asked() -> &'static Mutex<HashMap<String, Instant>> {
    static ASKED: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    ASKED.get_or_init(Mutex::default)
}

/// Remembers that a worker just asked for a download. The API and this run in one process.
pub fn asks(worker: &str) {
    let mut asked = asked().lock().unwrap_or_else(|e| e.into_inner());
    asked.retain(|_, at| at.elapsed() < ASKED_LATELY);
    asked.insert(worker.to_owned(), Instant::now());
}

/// Workers with an older program that could take a download right now and would notice it.
pub async fn eligible_acquisition_workers(pool: &PgPool) -> Result<i64> {
    let asked: Vec<String> = {
        let mut asked = asked().lock().unwrap_or_else(|e| e.into_inner());
        asked.retain(|_, at| at.elapsed() < ASKED_LATELY);
        asked.keys().cloned().collect()
    };
    if asked.is_empty() {
        return Ok(0);
    }
    Ok(sqlx::query_scalar(
        "select count(*) from workers w where w.status='active' and w.protocol<3
           and w.id::text=any($2) and w.tools->>'ytdlp' is not null
           and w.last_seen_at > now() - $1::bigint * interval '1 second'
           and coalesce((w.kinds->>'acquisition')::boolean,true)
           and coalesce((w.capabilities->>'acquisition')::boolean,false)
           and not exists(select 1 from volunteer_tasks t where t.worker_id=w.id and t.status='claimed')",
    )
    .bind(ONLINE_SECONDS)
    .bind(asked)
    .fetch_one(pool)
    .await?)
}

/// Private staging directory shared by the API (writes uploads) and the
/// acquisition worker (adopts them).
pub fn staging_dir() -> PathBuf {
    std::env::var_os("MINT_VOLUNTEER_STAGING_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("mint-volunteer-staging"))
}

pub fn prepare_staging() -> Result<PathBuf> {
    let dir = staging_dir();
    if !dir.exists() {
        fs::create_dir_all(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        bail!("volunteer staging directory must be a private directory owned by this user");
    }
    purge_stale(&dir);
    Ok(dir)
}

fn purge_stale(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .ok()
            .filter(|m| m.is_file())
            .and_then(|m| m.modified().ok())
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > STALE_STAGED);
        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

enum State {
    Open,
    Claimed {
        worker: String,
        progress: Option<f32>,
        expired: bool,
        age: Duration,
        /// Since it last said anything.
        quiet: Duration,
    },
    Uploaded {
        worker: Option<String>,
        path: PathBuf,
    },
    Ended,
}

async fn state(pool: &PgPool, id: &str) -> Result<State> {
    let Some(row) = sqlx::query(
        "select t.status, t.progress, t.staged_path, t.worker_id::text as worker_id, coalesce(w.name,'a volunteer') as worker,
                coalesce(t.lease_expires_at < now(), false) as expired,
                extract(epoch from now() - t.updated_at)::float8 as quiet,
                coalesce(extract(epoch from now() - t.claimed_at),0)::float8 as age
         from volunteer_tasks t left join workers w on w.id=t.worker_id where t.id=$1::uuid",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(State::Ended);
    };
    Ok(match row.try_get::<String, _>("status")?.as_str() {
        "open" => State::Open,
        "claimed" => State::Claimed {
            worker: row.try_get("worker")?,
            progress: row.try_get("progress")?,
            expired: row.try_get("expired")?,
            age: Duration::from_secs_f64(row.try_get::<f64, _>("age")?.max(0.0)),
            quiet: Duration::from_secs_f64(row.try_get::<f64, _>("quiet")?.max(0.0)),
        },
        "uploaded" => match row.try_get::<Option<String>, _>("staged_path")? {
            Some(path) => State::Uploaded {
                worker: row.try_get("worker_id")?,
                path: PathBuf::from(path),
            },
            None => State::Ended,
        },
        _ => State::Ended,
    })
}

async fn finish(pool: &PgPool, id: &str, status: &str, error: Option<&str>) {
    let _ = sqlx::query(
        "update volunteer_tasks set status=$2, error=coalesce($3,error), updated_at=now() where id=$1::uuid and status in ('open','claimed','uploaded')",
    )
    .bind(id)
    .bind(status)
    .bind(error)
    .execute(pool)
    .await;
}

pub(super) enum Handoff {
    Audio(DownloadedAudio),
    Local,
    Stale,
}

impl Worker {
    /// Offer the download to volunteers and wait for their upload. Anything
    /// other than an accepted file returns `Local` so the core downloads it.
    pub(super) async fn volunteer_download(
        &self,
        pool: &PgPool,
        claim: &db::Claim,
        stop: &mut tokio::sync::watch::Receiver<bool>,
        provider: &Songs,
        video_id: &str,
    ) -> std::result::Result<Handoff, Failure> {
        let Ok(config) = settings(pool).await else {
            return Ok(Handoff::Local);
        };
        if !config.acquisition {
            return Ok(Handoff::Local);
        }
        if !matches!(eligible_acquisition_workers(pool).await, Ok(n) if n > 0) {
            return Ok(Handoff::Local);
        }
        let snapshot = &claim.snapshot;
        let created: sqlx::Result<String> = sqlx::query_scalar(
            "insert into volunteer_tasks(track_id,video_id,title,artist,album,duration_sec)
             values($1::uuid,$2,$3,$4,$5,$6) returning id::text",
        )
        .bind(&snapshot.track_id)
        .bind(video_id)
        .bind(&snapshot.title)
        .bind(&snapshot.artist)
        .bind(&snapshot.album)
        .bind(snapshot.duration)
        .fetch_one(pool)
        .await;
        let Ok(id) = created else {
            return Ok(Handoff::Local);
        };
        let report = |detail: &str, progress: f32| {
            let detail = detail.to_owned();
            async move { database(db::stage(pool, claim, "searching", &detail, progress)).await }
        };
        match report("Waiting for a volunteer worker", START).await {
            Ok(true) => self.publish(pool, &claim.snapshot.track_id).await,
            Ok(false) => {
                finish(pool, &id, "cancelled", None).await;
                return Ok(Handoff::Stale);
            }
            Err(_) => {
                finish(pool, &id, "cancelled", None).await;
                return Err(Failure::retry("The acquisition database is unavailable."));
            }
        }
        let started = Instant::now();
        let pickup = Duration::from_secs(config.pickup_seconds as u64).min(PICKUP);
        let mut taken_after = None;
        let mut renew = tokio::time::Instant::now() + HEARTBEAT;
        let mut reported = START;
        let mut label = String::new();
        loop {
            tokio::select! {
                _ = stopped(stop) => {
                    finish(pool, &id, "cancelled", None).await;
                    return Err(Failure::cancelled());
                }
                _ = sleep(Duration::from_secs(1)) => {}
            }
            let current = match state(pool, &id).await {
                Ok(current) => current,
                Err(_) => continue,
            };
            match current {
                State::Open => {
                    if started.elapsed() > pickup {
                        let taken = sqlx::query("update volunteer_tasks set status='cancelled', updated_at=now() where id=$1::uuid and status='open'")
                            .bind(&id)
                            .execute(pool)
                            .await
                            .map(|r| r.rows_affected() == 1)
                            .unwrap_or(false);
                        if taken {
                            return Ok(Handoff::Local);
                        }
                    }
                }
                State::Claimed {
                    worker,
                    progress,
                    expired,
                    age,
                    quiet: _,
                } => {
                    if expired || age > MAX_CLAIMED {
                        finish(
                            pool,
                            &id,
                            "failed",
                            Some("The volunteer stopped responding."),
                        )
                        .await;
                        return Ok(Handoff::Local);
                    }
                    taken_after.get_or_insert_with(|| started.elapsed());
                    let detail = format!("Downloading via {worker}");
                    let value = START + (END - START) * progress.unwrap_or(0.0).clamp(0.0, 1.0);
                    if detail != label || value - reported >= 0.01 {
                        label = detail.clone();
                        reported = value;
                        match report(&detail, value).await {
                            Ok(true) => self.publish(pool, &claim.snapshot.track_id).await,
                            Ok(false) => {
                                finish(pool, &id, "cancelled", None).await;
                                return Ok(Handoff::Stale);
                            }
                            Err(_) => {}
                        }
                    }
                }
                State::Uploaded { worker, path } => {
                    return Ok(
                        match provider.adopt(&path, self.limits.max_input_bytes).await {
                            Ok(audio) => {
                                finish(pool, &id, "done", None).await;
                                let (whole, start) = (started.elapsed(), taken_after.unwrap_or_default());
                                Handoff::Audio(DownloadedAudio {
                                    worker,
                                    start_ms: start.as_millis() as u64,
                                    fetch_ms: (whole - start).as_millis() as u64,
                                    ..audio
                                })
                            }
                            Err(_) => {
                                finish(
                                    pool,
                                    &id,
                                    "failed",
                                    Some("The uploaded audio was not usable."),
                                )
                                .await;
                                Handoff::Local
                            }
                        },
                    );
                }
                State::Ended => return Ok(Handoff::Local),
            }
            if tokio::time::Instant::now() >= renew {
                renew = tokio::time::Instant::now() + HEARTBEAT;
                match database(db::renew(pool, claim)).await {
                    Ok(true) => {}
                    Ok(false) => {
                        finish(pool, &id, "cancelled", None).await;
                        return Ok(Handoff::Stale);
                    }
                    Err(_) => {
                        finish(pool, &id, "cancelled", None).await;
                        return Err(Failure::retry(
                            "The acquisition lease could not be renewed.",
                        ));
                    }
                }
            }
        }
    }
}

/// A song that a volunteer said they have, for [`fetch_from`].
pub struct Task<'a> {
    pub track: &'a str,
    pub worker: &'a str,
    pub plugin: &'a str,
    pub item: &'a str,
    pub title: &'a str,
    pub artist: &'a str,
    pub album: Option<&'a str>,
    pub seconds: i32,
}

/// Cancels a task whose song nobody waits for any more.
struct Given<'a>(&'a PgPool, Option<String>);

impl Drop for Given<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.1.take() {
            let pool = self.0.clone();
            tokio::spawn(async move { finish(&pool, &id, "cancelled", None).await });
        }
    }
}

/// Has one volunteer fetch one song and returns the file, which has no name any more, with the time
/// until its first byte and the rest. `told` hears how far the volunteer is, from 0 to 1. `given` is called once the task is there.
pub async fn fetch_from(
    pool: &PgPool,
    task: &Task<'_>,
    given: impl FnOnce(),
    told: impl Fn(f32),
) -> std::result::Result<(File, u64, Duration, Duration), String> {
    let database = |_| "Mint’s database didn’t answer.".to_owned();
    let id: String = sqlx::query_scalar(
        "insert into volunteer_tasks(track_id,worker_id,plugin,item_id,title,artist,album,duration_sec)
         values($1::uuid,$2::uuid,$3,$4,$5,$6,$7,$8) returning id::text",
    )
    .bind(task.track)
    .bind(task.worker)
    .bind(task.plugin)
    .bind(task.item)
    .bind(task.title)
    .bind(task.artist)
    .bind(task.album)
    .bind(task.seconds)
    .fetch_one(pool)
    .await
    .map_err(database)?;
    let mut held = Given(pool, Some(id.clone()));
    given();
    let started = Instant::now();
    let mut first = None;
    loop {
        sleep(Duration::from_millis(250)).await;
        match state(pool, &id).await {
            Err(_) => {}
            Ok(State::Open) if started.elapsed() > PICKUP => return Err("The volunteer’s computer went away.".into()),
            Ok(State::Open) => {}
            Ok(State::Claimed { progress, quiet, age, .. }) => {
                if quiet > QUIET || age > MAX_CLAIMED {
                    return Err("The volunteer’s computer stopped answering.".into());
                }
                let progress = progress.unwrap_or_default();
                if progress > 0.0 {
                    first.get_or_insert_with(|| started.elapsed());
                }
                told(progress.clamp(0.0, 1.0));
            }
            Ok(State::Uploaded { path, .. }) => {
                held.1 = None;
                let taken = tokio::task::spawn_blocking(move || take_staged(&path)).await.ok().and_then(std::io::Result::ok);
                let Some((file, bytes)) = taken else {
                    finish(pool, &id, "failed", Some("The uploaded audio was not usable.")).await;
                    return Err("What the volunteer sent couldn’t be used.".into());
                };
                finish(pool, &id, "done", None).await;
                let (whole, first) = (started.elapsed(), first.unwrap_or_else(|| started.elapsed()));
                return Ok((file, bytes, first.min(whole), whole.saturating_sub(first)));
            }
            Ok(State::Ended) => {
                held.1 = None;
                return Err("The volunteer’s computer couldn’t fetch it.".into());
            }
        }
    }
}

/// Opens a staged upload and takes its name away, so that it goes when it is closed.
fn take_staged(path: &Path) -> std::io::Result<(File, u64)> {
    let canonical = fs::canonicalize(path)?;
    if canonical.parent() != fs::canonicalize(staging_dir()).ok().as_deref() {
        return Err(std::io::Error::other("outside staging"));
    }
    let file = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&canonical)?;
    fs::remove_file(&canonical)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(std::io::Error::other("not a file"));
    }
    Ok((file, meta.len()))
}

/// Copies a staged upload into a private unnamed file and removes the staged
/// copy. The staged file is only trusted after the container is sniffed.
pub(super) fn adopt_staged(
    scratch: &File,
    path: &Path,
    max_bytes: u64,
) -> std::io::Result<(File, u64)> {
    let staging = staging_dir();
    let canonical = fs::canonicalize(path)?;
    if canonical.parent() != fs::canonicalize(&staging).ok().as_deref() {
        return Err(std::io::Error::other("outside staging"));
    }
    let mut source = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&canonical)?;
    let meta = source.metadata()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max_bytes {
        let _ = fs::remove_file(&canonical);
        return Err(std::io::Error::other("bad size"));
    }
    let mut head = [0u8; 12];
    source.read_exact(&mut head)?;
    let webm = head[..4] == [0x1A, 0x45, 0xDF, 0xA3];
    let mp4 = &head[4..8] == b"ftyp";
    if !webm && !mp4 {
        let _ = fs::remove_file(&canonical);
        return Err(std::io::Error::other("not webm or mp4"));
    }
    let mut out = super::download::unnamed(scratch)?;
    out.write_all(&head)?;
    let copied = std::io::copy(&mut source, &mut out)? + head.len() as u64;
    out.flush()?;
    let _ = fs::remove_file(&canonical);
    if copied != meta.len() {
        return Err(std::io::Error::other("short copy"));
    }
    std::io::Seek::seek(&mut out, std::io::SeekFrom::Start(0))?;
    Ok((out, copied))
}
