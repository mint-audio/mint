//! Local analysis scheduler supervised by the Rust runtime.
//!
//! The caller must stop and await the returned handle before shutting down its
//! runtime. Only trusted, correctly mapped media roots and private executables
//! may be configured. This scheduler uses a dedicated PostgreSQL session lock
//! in addition to the coordinator's cross-worker transactional claim lock.

use std::{
    future::Future,
    panic::AssertUnwindSafe,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use futures_util::FutureExt;
pub use mint_analysis_lease::decoder::{Limits as DecoderLimits, Tools as DecoderTools};
pub use mint_analysis_lease::v3::ModelTier;
use mint_analysis_lease::{
    engine::{self, EngineError, SourceFingerprint},
    Caller, Controls, Coordinator, ExecutionMode, FinishMeta, Lease, Telemetry, ValidatedAnalysis,
    WorkerMode,
};
use sqlx::{PgConnection, PgPool};
use tokio::{
    sync::watch,
    task::{JoinHandle, JoinSet},
    time::{interval, interval_at, sleep_until, timeout, timeout_at, Instant, MissedTickBehavior},
};

use crate::analysis_media::{AnalysisMedia, MediaRoots, MAX_ORIGINAL_BYTES};

const TICK: Duration = Duration::from_secs(2);
const HEARTBEAT: Duration = Duration::from_secs(15);
const MAINTENANCE: Duration = Duration::from_secs(60);
const DB_TIMEOUT: Duration = Duration::from_secs(5);
const ENGINE_VERSION: &str = "mint-dsp-v3";
const CAPABILITIES: &[&str] = &[
    "dsp-v3",
    "dsp-v2",
    "beats",
    "sections",
    "chromaprint",
    "ebur128",
    "bark12",
    "mfcc13",
    "hpcp-key",
    "genre-mood",
];
const OWNER_LOCK: &str =
    "select pg_try_advisory_lock(hashtextextended('mint-rust-analysis-scheduler', 0))";

/// All ceilings are per operation. The media client's byte cap must be set no
/// higher than the desired download cap; it independently enforces 2 GiB.
#[derive(Clone)]
pub struct WorkerConfig {
    pub roots: MediaRoots,
    pub tools: DecoderTools,
    pub limits: DecoderLimits,
    pub max_parallel: usize,
    pub force_remote_only: bool,
    /// Optional learned tier (tags, embeddings); DSP-only analysis when absent.
    pub models: Option<Arc<dyn ModelTier>>,
}

/// Loads the verified model pack from `dir`. Requires the `ml` feature.
pub fn load_models(dir: &std::path::Path) -> Result<Arc<dyn ModelTier>> {
    #[cfg(feature = "ml")]
    {
        let pack = mint_analysis_lease::v3::ml::EffnetPack::load(dir)
            .map_err(|error| anyhow!("model pack {}: {error}", dir.display()))?;
        Ok(Arc::new(pack))
    }
    #[cfg(not(feature = "ml"))]
    {
        bail!(
            "model pack {} requires a build with the ml feature",
            dir.display()
        )
    }
}

impl WorkerConfig {
    fn validate(&self, media: &AnalysisMedia) -> Result<()> {
        let limits = &self.limits;
        if !(1..=4).contains(&self.max_parallel)
            || !self.tools.ffmpeg.is_absolute()
            || !self.tools.ffprobe.is_absolute()
            || limits.max_input_bytes == 0
            || limits.max_input_bytes > MAX_ORIGINAL_BYTES
            || media.max_bytes() > limits.max_input_bytes
            || limits.max_pcm_bytes == 0
            || limits.max_pcm_bytes > 4 * 1024 * 1024 * 1024
            || limits.max_probe_bytes == 0
            || limits.max_probe_bytes > 1024 * 1024
            || limits.max_stderr_bytes == 0
            || limits.max_stderr_bytes > 16 * 1024 * 1024
            || limits.max_duration.is_zero()
            || limits.max_duration > Duration::from_secs(7200)
            || limits.timeout.is_zero()
            || limits.timeout > Duration::from_secs(900)
        {
            bail!("invalid local analysis worker configuration");
        }
        Ok(())
    }
}

/// Outcomes settled by this scheduler, not counts of all database work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerReport {
    pub completed: u64,
    pub failed: u64,
    pub released: u64,
    pub discarded: u64,
}

/// Owns the scheduler. Dropping it requests cancellation; use `shutdown` or
/// `wait` to observe errors and guarantee all decoders have been drained.
pub struct WorkerHandle {
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<Result<WorkerReport>>>,
}

impl WorkerHandle {
    pub fn request_stop(&self) {
        let _ = self.stop.send(true);
    }

    pub async fn shutdown(mut self) -> Result<WorkerReport> {
        self.request_stop();
        self.join().await
    }

    /// Waits for termination without requesting it. Dropping this wait does
    /// not detach the scheduler; the handle can still be shut down and joined.
    pub async fn wait(&mut self) -> Result<WorkerReport> {
        self.join().await
    }

    async fn join(&mut self) -> Result<WorkerReport> {
        let task = self
            .task
            .as_mut()
            .ok_or_else(|| anyhow!("analysis worker already joined"))?;
        let result = task
            .await
            .map_err(|_| anyhow!("analysis worker task failed"))
            .and_then(|result| result);
        self.task.take();
        result
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.request_stop();
    }
}

/// Starts the scheduler after obtaining its exclusive session lock.
/// The pool must connect to the same database used by all analysis workers;
/// transaction-pooling proxies cannot safely retain this session lock.
pub async fn start(
    pool: PgPool,
    media: AnalysisMedia,
    config: WorkerConfig,
) -> Result<WorkerHandle> {
    config.validate(&media)?;
    let mut owner = database(pool.acquire()).await?.detach();
    let acquired: bool = database(sqlx::query_scalar(OWNER_LOCK).fetch_one(&mut owner)).await?;
    if !acquired {
        bail!("another Rust analysis scheduler is active");
    }
    let nonce: String =
        database(sqlx::query_scalar("select gen_random_uuid()::text").fetch_one(&mut owner))
            .await?;
    let (stop, receiver) = watch::channel(false);
    let coordinator = Coordinator::new(pool, config.force_remote_only);
    let task = tokio::spawn(supervise(
        coordinator,
        media,
        config,
        owner,
        format!("rust-analysis-{nonce}"),
        stop.clone(),
        receiver,
    ));
    Ok(WorkerHandle {
        stop,
        task: Some(task),
    })
}

async fn database<T, E>(operation: impl Future<Output = std::result::Result<T, E>>) -> Result<T> {
    timeout(DB_TIMEOUT, operation)
        .await
        .map_err(|_| anyhow!("analysis database operation timed out"))?
        .map_err(|_| anyhow!("analysis database operation failed"))
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|requested| *requested).await;
}

fn scheduler_telemetry() -> Telemetry {
    Telemetry {
        active_track_id: Some(None),
        engine_version: "scheduler".to_owned(),
        capabilities: Vec::new(),
        last_error: None,
    }
}

fn slot_telemetry(clear_active: bool) -> Telemetry {
    Telemetry {
        active_track_id: clear_active.then_some(None),
        engine_version: ENGINE_VERSION.to_owned(),
        capabilities: CAPABILITIES
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        last_error: None,
    }
}

struct Slot {
    id: String,
    registered: bool,
    busy: bool,
}

enum JobOutcome {
    Completed,
    Failed,
    Released,
    Discarded,
}

fn record(report: &mut WorkerReport, outcome: JobOutcome) {
    match outcome {
        JobOutcome::Completed => report.completed += 1,
        JobOutcome::Failed => report.failed += 1,
        JobOutcome::Released => report.released += 1,
        JobOutcome::Discarded => report.discarded += 1,
    }
}

async fn supervise(
    coordinator: Coordinator,
    media: AnalysisMedia,
    config: WorkerConfig,
    mut owner: PgConnection,
    id: String,
    stop_signal: watch::Sender<bool>,
    mut stop: watch::Receiver<bool>,
) -> Result<WorkerReport> {
    let mut jobs: JoinSet<(usize, Result<JobOutcome>)> = JoinSet::new();
    let mut slots: Vec<_> = (0..config.max_parallel)
        .map(|index| Slot {
            id: format!("{id}-slot-{index}"),
            registered: false,
            busy: false,
        })
        .collect();
    let mut report = WorkerReport::default();
    let mut ticker = interval(TICK);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut last_heartbeat = None;
    let mut last_maintenance = None;
    let mut last_claim = None;
    let mut fatal = None;
    loop {
        tokio::select! {
            biased;
            _ = stopped(&mut stop) => break,
            result = jobs.join_next(), if !jobs.is_empty() => {
                match result {
                    Some(Ok((slot, Ok(outcome)))) => {
                        slots[slot].busy = false;
                        record(&mut report, outcome);
                    }
                    Some(Ok((slot, Err(error)))) => {
                        slots[slot].busy = false;
                        fatal = Some(error);
                        break;
                    }
                    Some(Err(_)) => {
                        fatal = Some(anyhow!("analysis worker task failed"));
                        break;
                    }
                    None => {}
                }
            }
            _ = ticker.tick() => {
                let tick_stop = stop.clone();
                let result = AssertUnwindSafe(async {
                    database(sqlx::query("select 1").execute(&mut owner)).await?;
                    if *tick_stop.borrow() { return Ok(()); }
                    database(coordinator.advance_backfill()).await?;
                    if *tick_stop.borrow() { return Ok(()); }
                    let controls = database(coordinator.controls()).await?;
                    if *tick_stop.borrow() { return Ok(()); }
                    let now = Instant::now();
                    if last_heartbeat.is_none_or(|last| now.duration_since(last) >= HEARTBEAT) {
                        database(coordinator.heartbeat(&id, WorkerMode::Coordinator, None, scheduler_telemetry())).await?;
                        for slot in slots.iter().filter(|slot| slot.registered) {
                            if *tick_stop.borrow() { return Ok(()); }
                            database(coordinator.heartbeat(&slot.id, WorkerMode::Local, None, slot_telemetry(false))).await?;
                        }
                        last_heartbeat = Some(Instant::now());
                    }
                    if *tick_stop.borrow() { return Ok(()); }
                    if controls.enabled && !controls.paused
                        && last_maintenance.is_none_or(|last| now.duration_since(last) >= MAINTENANCE)
                    {
                        database(coordinator.periodic_maintenance()).await?;
                        last_maintenance = Some(Instant::now());
                    }
                    if *tick_stop.borrow() || !controls.enabled || controls.paused || controls.execution_mode == ExecutionMode::RemoteOnly
                        || last_claim.is_some_and(|last: Instant| now.duration_since(last) < Duration::from_secs(controls.interval_sec as u64))
                    {
                        return Ok(());
                    }
                    let allowed = config.max_parallel.min(controls.concurrency as usize);
                    while jobs.len() < allowed && !*tick_stop.borrow() {
                        let Some(index) = slots.iter().position(|slot| !slot.busy) else { break };
                        let slot = &mut slots[index];
                        if !slot.registered {
                            database(coordinator.heartbeat(&slot.id, WorkerMode::Local, None, slot_telemetry(true))).await?;
                            slot.registered = true;
                        }
                        if *tick_stop.borrow() { break; }
                        let Some(lease) = database(coordinator.claim(Caller::Local, Some(&slot.id))).await? else { break };
                        if *tick_stop.borrow() {
                            let rows = database(coordinator.release(lease.lease_id, None)).await?;
                            database(coordinator.heartbeat(&slot.id, WorkerMode::Local, None, slot_telemetry(true))).await?;
                            if rows.contains(&lease.track_id) {
                                report.released += 1;
                            } else {
                                report.discarded += 1;
                            }
                            break;
                        }
                        last_claim = Some(Instant::now());
                        slot.busy = true;
                        let context = JobContext {
                            coordinator: coordinator.clone(),
                            media: media.clone(),
                            config: config.clone(),
                            worker_id: slot.id.clone(),
                            lease,
                            stop: tick_stop.clone(),
                        };
                        jobs.spawn(async move { (index, run_lease(context).await) });
                    }
                    Ok::<_, anyhow::Error>(())
                }).catch_unwind().await;
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        fatal = Some(error);
                        break;
                    }
                    Err(_) => {
                        fatal = Some(anyhow!("analysis scheduler task failed"));
                        break;
                    }
                }
            }
        }
    }
    let _ = stop_signal.send(true);
    while let Some(result) = jobs.join_next().await {
        match result {
            Ok((_, Ok(outcome))) => record(&mut report, outcome),
            Ok((_, Err(error))) => {
                if fatal.is_none() {
                    fatal = Some(error);
                }
            }
            Err(_) => {
                if fatal.is_none() {
                    fatal = Some(anyhow!("analysis worker task failed"));
                }
            }
        }
    }
    drop(owner);
    match fatal {
        Some(error) => Err(error),
        None => Ok(report),
    }
}

struct JobContext {
    coordinator: Coordinator,
    media: AnalysisMedia,
    config: WorkerConfig,
    worker_id: String,
    lease: Lease,
    stop: watch::Receiver<bool>,
}

async fn current(coordinator: &Coordinator, lease: &Lease) -> Result<bool> {
    let (active, controls): (_, Controls) = tokio::try_join!(
        database(coordinator.active(lease.lease_id)),
        database(coordinator.controls())
    )?;
    Ok(controls.enabled
        && !controls.paused
        && controls.execution_mode != ExecutionMode::RemoteOnly
        && active.is_some_and(|active| {
            active.track_id == lease.track_id
                && active.file_path.as_deref() == Some(lease.file_path.as_str())
        }))
}

enum Observed<T> {
    Ready(T),
    Stopped,
    Changed,
    Deadline,
    Database,
}

async fn observe<T>(
    operation: impl Future<Output = T>,
    coordinator: &Coordinator,
    lease: &Lease,
    stop: &mut watch::Receiver<bool>,
    deadline: Instant,
) -> Observed<T> {
    tokio::pin!(operation);
    let mut ticker = interval_at(Instant::now() + TICK, TICK);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = stopped(stop) => return Observed::Stopped,
            _ = sleep_until(deadline) => return Observed::Deadline,
            result = &mut operation => return Observed::Ready(result),
            _ = ticker.tick() => {
                tokio::select! {
                    biased;
                    _ = stopped(stop) => return Observed::Stopped,
                    _ = sleep_until(deadline) => return Observed::Deadline,
                    result = current(coordinator, lease) => match result {
                        Ok(true) => {},
                        Ok(false) => return Observed::Changed,
                        Err(_) => return Observed::Database,
                    },
                }
            }
        }
    }
}

async fn release(context: &JobContext) -> Result<JobOutcome> {
    let rows = database(context.coordinator.release(context.lease.lease_id, None)).await?;
    database(context.coordinator.heartbeat(
        &context.worker_id,
        WorkerMode::Local,
        None,
        slot_telemetry(true),
    ))
    .await?;
    if rows.contains(&context.lease.track_id) {
        Ok(JobOutcome::Released)
    } else {
        Ok(JobOutcome::Discarded)
    }
}

async fn available(context: &mut JobContext) -> Result<bool> {
    tokio::select! {
        biased;
        _ = stopped(&mut context.stop) => Ok(false),
        result = current(&context.coordinator, &context.lease) => result,
    }
}

async fn fail(context: &mut JobContext, started: Instant, message: &str) -> Result<JobOutcome> {
    if !available(context).await? {
        return release(context).await;
    }
    let meta = FinishMeta {
        worker_id: Some(&context.worker_id),
        duration_ms: Some(started.elapsed().as_secs_f64() * 1000.0),
        engine_version: Some(ENGINE_VERSION),
    };
    if *context.stop.borrow() {
        return release(context).await;
    }
    let rows = database(context.coordinator.finish(
        context.lease.lease_id,
        None,
        Some(message),
        meta,
    ))
    .await?;
    if rows.contains(&context.lease.track_id) {
        Ok(JobOutcome::Failed)
    } else {
        release(context).await
    }
}

struct RunningEngine {
    cancel: Arc<AtomicBool>,
    task: Option<JoinHandle<std::result::Result<ValidatedAnalysis, EngineError>>>,
    completion: mpsc::Receiver<()>,
}

impl Drop for RunningEngine {
    fn drop(&mut self) {
        if self.task.is_some() {
            self.cancel.store(true, Ordering::Release);
            // Even unexpected task cancellation must not detach the decoder.
            let _ = self.completion.recv();
        }
    }
}

async fn run_lease(mut context: JobContext) -> Result<JobOutcome> {
    let started = Instant::now();
    let total = context.config.limits.timeout.min(Duration::from_secs(
        context.lease.controls.timeout_sec as u64,
    ));
    let deadline = started + total;
    let location = match context
        .config
        .roots
        .select(Some(&context.lease.file_path), None)
    {
        Ok(location) => location,
        Err(_) => return fail(&mut context, started, "Analysis source path is invalid").await,
    };
    if !available(&mut context).await? {
        return release(&context).await;
    }
    let download = observe(
        context
            .media
            .download_wait(location.root, &location.id, deadline),
        &context.coordinator,
        &context.lease,
        &mut context.stop,
        deadline,
    )
    .await;
    let downloaded = match download {
        Observed::Ready(Ok(downloaded)) => downloaded,
        Observed::Ready(Err(_)) if Instant::now() >= deadline => {
            return fail(&mut context, started, "Analysis timed out").await
        }
        Observed::Ready(Err(_)) => {
            return fail(
                &mut context,
                started,
                "Analysis media unavailable or changed",
            )
            .await
        }
        Observed::Stopped | Observed::Changed => return release(&context).await,
        Observed::Deadline => return fail(&mut context, started, "Analysis timed out").await,
        Observed::Database => {
            let _ = release(&context).await;
            bail!("analysis lease monitoring failed");
        }
    };
    let fingerprint = downloaded.fingerprint;
    let mut limits = context.config.limits.clone();
    limits.max_duration = limits.max_duration.min(Duration::from_secs(
        context.lease.controls.max_duration_sec as u64,
    ));
    limits.timeout = deadline.saturating_duration_since(Instant::now());
    if limits.timeout.is_zero() {
        return fail(&mut context, started, "Analysis timed out").await;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let tools = context.config.tools.clone();
    let models = context.config.models.clone();
    let source = SourceFingerprint {
        bytes: fingerprint.size_bytes,
        mtime_ms: fingerprint.mtime_ms,
    };
    let file = downloaded.file;
    if *context.stop.borrow() {
        return release(&context).await;
    }
    let (completion_tx, completion) = mpsc::channel();
    let task = tokio::task::spawn_blocking(move || {
        let _completion = completion_tx;
        engine::analyze_v3(&file, &tools, &limits, source, &flag, models.as_deref()).map(
            |(analysis, model_error)| {
                if let Some(error) = model_error {
                    eprintln!("analysis model tier skipped: {error}");
                }
                analysis
            },
        )
    });
    let mut engine = RunningEngine {
        cancel,
        task: Some(task),
        completion,
    };
    let outcome = observe(
        engine.task.as_mut().expect("engine task present"),
        &context.coordinator,
        &context.lease,
        &mut context.stop,
        deadline,
    )
    .await;
    let result = match outcome {
        Observed::Ready(result) => {
            engine.task.take();
            match result {
                Ok(Ok(result)) => result,
                Ok(Err(EngineError::Timeout)) => {
                    return fail(&mut context, started, "Analysis timed out").await
                }
                Ok(Err(error)) => return fail(&mut context, started, &error.to_string()).await,
                _ => return fail(&mut context, started, "Audio analysis failed").await,
            }
        }
        other => {
            engine.cancel.store(true, Ordering::Release);
            if let Some(task) = engine.task.as_mut() {
                let _ = task.await;
            }
            engine.task.take();
            return match other {
                Observed::Stopped | Observed::Changed => release(&context).await,
                Observed::Deadline => fail(&mut context, started, "Analysis timed out").await,
                Observed::Database => {
                    let _ = release(&context).await;
                    Err(anyhow!("analysis lease monitoring failed"))
                }
                Observed::Ready(_) => unreachable!(),
            };
        }
    };
    let fp = &result.as_json()["fingerprint"];
    if fp["bytes"].as_u64() != Some(fingerprint.size_bytes)
        || fp["mtimeMs"].as_f64() != Some(fingerprint.mtime_ms)
    {
        return fail(&mut context, started, "Analysis fingerprint is invalid").await;
    }
    match timeout_at(deadline, available(&mut context)).await {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => return release(&context).await,
        Ok(Err(error)) => {
            let _ = release(&context).await;
            return Err(error);
        }
        Err(_) => return fail(&mut context, started, "Analysis timed out").await,
    }
    let check = observe(
        context
            .media
            .matches_current_wait(location.root, &location.id, &fingerprint, deadline),
        &context.coordinator,
        &context.lease,
        &mut context.stop,
        deadline,
    )
    .await;
    match check {
        Observed::Ready(Ok(true)) => {}
        Observed::Ready(Err(_)) if Instant::now() >= deadline => {
            return fail(&mut context, started, "Analysis timed out").await
        }
        Observed::Ready(_) => {
            return fail(
                &mut context,
                started,
                "Analysis source unavailable or changed",
            )
            .await
        }
        Observed::Stopped | Observed::Changed => return release(&context).await,
        Observed::Deadline => return fail(&mut context, started, "Analysis timed out").await,
        Observed::Database => {
            let _ = release(&context).await;
            bail!("analysis lease monitoring failed");
        }
    }
    match timeout_at(deadline, available(&mut context)).await {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => return release(&context).await,
        Ok(Err(error)) => {
            let _ = release(&context).await;
            return Err(error);
        }
        Err(_) => return fail(&mut context, started, "Analysis timed out").await,
    }
    finish(&mut context, started, deadline, &result).await
}

async fn finish(
    context: &mut JobContext,
    started: Instant,
    deadline: Instant,
    result: &ValidatedAnalysis,
) -> Result<JobOutcome> {
    let meta = FinishMeta {
        worker_id: Some(&context.worker_id),
        duration_ms: Some(started.elapsed().as_secs_f64() * 1000.0),
        engine_version: Some(ENGINE_VERSION),
    };
    if *context.stop.borrow() {
        return release(context).await;
    }
    let rows = timeout_at(
        deadline,
        database(
            context
                .coordinator
                .finish(context.lease.lease_id, Some(result), None, meta),
        ),
    )
    .await
    .map_err(|_| anyhow!("analysis database operation timed out"))??;
    if rows.contains(&context.lease.track_id) {
        Ok(JobOutcome::Completed)
    } else {
        release(context).await
    }
}
