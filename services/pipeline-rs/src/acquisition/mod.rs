//! Durable acquisition of operator-authorized Lidarr files and of songs from the music plugin.
//!
//! The supervisor must run [`Worker::run`] as part of the normal pipeline,
//! after applying the `acquisition_jobs` migration and draining older Node
//! acquire/finalize workers. Request producers should lock the track before its
//! job and call [`enqueue_in`] in the transaction storing the member's request.
//! Existing queued `user_tracks.origin = 'request'` rows are also admitted
//! automatically.
//!
//! Lidarr is queried read-only. The music plugin requires immutable, verified source-scoped
//! official-audio (ATV/OMV) evidence; legacy pinned videos are never substituted or auto-approved.
//! A verified video that won't play, or (later, by the `upgrade` check) has poorer audio, may be
//! replaced by another upload of the same recording, but only with fresh catalog evidence for that upload.
//! This worker does not start Lidarr searches or resolve missing recording IDs.
//! An unavailable or insufficiently identified
//! source remains retryable or fails for review. The output is a separately
//! copied and fully decoded file; source and original files are never modified.
//! A lossless codec describes the container/codec, not source provenance.
//!
//! All participating writers must honor the PostgreSQL job token and must
//! cancel/requeue through the job row. The filesystem roots and executables
//! are operator-trusted; Linux `/proc`, `openat`, `renameat2` and `close_range`
//! are required. Descriptor/path rechecks detect ordinary replacement but
//! cannot make a database commit atomic with untrusted filesystem mutations.

pub mod choose;
mod db;
pub mod import_match;
pub mod import_resolution;
pub mod links;
pub mod offers;
pub mod suppliers;
mod media;
mod provider;
mod source;
pub mod covers;
mod tidy;
mod upgrade;
pub mod videos;
pub mod volunteer;
mod download;

use std::{
    borrow::Cow,
    future::Future,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use crate::storage::{self, Space};
use anyhow::{anyhow, bail, Result};
use futures_util::future::join_all;
#[allow(unused_imports)] // For the API.
pub use db::replace_file;
pub use db::{
    cancel_in, current_source_in, enqueue_in, pick_version_in, requeue_failed_in, EnqueueResult, Picked,
};
#[cfg(test)]
#[allow(unused_imports)] // For tests/acquisition.rs, which includes this module.
pub(crate) use db::{claim, enqueue_bulk_in, Claimed};
pub use mint_analysis_lease::decoder::{Limits as AudioLimits, Tools as AudioTools};
use mint_plugin::download::{Progress, MAX_BYTES};
#[allow(unused_imports)] // For the API.
pub use media::{inspect, keep, Kept};
pub use provider::Lidarr;
use redis::AsyncConnectionConfig;
use serde_json::Value;
use offers::{Outcome, Plan, Wanted};
pub use source::{valid_video_id, PinnedSong};
use sqlx::{postgres::PgListener, PgPool};
use suppliers::{Supplied, Suppliers};
use tokio::{
    sync::{watch, OwnedSemaphorePermit, Semaphore},
    time::{sleep, timeout},
};
use url::Url;
pub use download::{preview, Songs, DownloadError};
#[allow(unused_imports)] // For the API.
pub use download::Downloader;

const DB_TIMEOUT: Duration = Duration::from_secs(45);
const REDIS_TIMEOUT: Duration = Duration::from_secs(5);
const HEARTBEAT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_secs(2);
/// A queued song wakes every lane, so one is enough to look for what comes due by itself.
const IDLE: Duration = Duration::from_secs(30);
const PROGRESS: Duration = Duration::from_secs(2);
/// Songs in hand at once. Only [`DOWNLOADS`] of them fetch from Songs; the rest are importing or
/// asking the catalog for another upload.
/// Failures in a row before a lane gives up, and Mint restarts.
const TRIES: u32 = 20;
const LANES: usize = 6;
const DOWNLOADS: usize = 2;
/// Longest a listener waits while the catalog is asked for another upload.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(6);
/// How far another upload of the same recording may differ in length.
const SAME_LENGTH: u32 = 10;
const MAX_INPUT: u64 = 2 * 1024 * 1024 * 1024;

/// Pass the same media roots used by the private media service. The acquired
/// root must be writable and separate from both the Lidarr and original roots.
/// `redis_url` enables best-effort public events; it is mandatory when
/// `require_library_index` is true. Do not use a transaction-pooling proxy
/// that changes transaction semantics.
pub struct WorkerConfig {
    pub lidarr: Option<Lidarr>,
    pub songs: Option<Songs>,
    pub acquired_root: PathBuf,
    pub original_root: Option<PathBuf>,
    pub tools: AudioTools,
    pub limits: AudioLimits,
    pub max_attempts: i32,
    pub redis_url: Option<String>,
    pub require_library_index: bool,
    /// Catalog asked for another upload when one won't play. Without it, none is tried.
    pub catalog_url: Option<String>,
    /// Whether listeners may switch to music videos. When not, saved ones are deleted.
    pub music_videos: bool,
}

/// A bounded worker. Multiple instances share PostgreSQL fenced claims.
pub struct Worker {
    provider: Option<Lidarr>,
    songs: Option<Songs>,
    roots: Arc<media::Roots>,
    tools: AudioTools,
    limits: AudioLimits,
    max_attempts: i32,
    redis: Option<redis::Client>,
    require_library_index: bool,
    catalog: Option<String>,
    music_videos: bool,
    suppliers: Option<Arc<dyn Suppliers>>,
    downloads: Arc<Semaphore>,
    full: AtomicBool,
    room: fn(Space) -> bool,
}

impl Worker {
    pub fn new(config: WorkerConfig) -> Result<Self> {
        let limits = &config.limits;
        if !cfg!(target_os = "linux")
            || !config.tools.ffmpeg.is_absolute()
            || !config.tools.ffprobe.is_absolute()
            || !(1..=8).contains(&config.max_attempts)
            || limits.max_input_bytes == 0
            || limits.max_input_bytes > MAX_INPUT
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
            || (config.require_library_index && config.redis_url.is_none())
            || (config.lidarr.is_some() && config.songs.is_some())
        {
            bail!("Invalid acquisition worker configuration");
        }
        let redis = config.redis_url.as_deref().map(redis_client).transpose()?;
        let roots = media::Roots::new(
            config
                .lidarr
                .as_ref()
                .map(|provider| provider.source_root.as_path()),
            &config.acquired_root,
            config.original_root.as_deref(),
        )?;
        Ok(Self {
            provider: config.lidarr,
            songs: config.songs,
            roots: Arc::new(roots),
            tools: config.tools,
            limits: config.limits,
            max_attempts: config.max_attempts,
            redis,
            require_library_index: config.require_library_index,
            catalog: config.catalog_url,
            music_videos: config.music_videos,
            suppliers: None,
            downloads: Arc::new(Semaphore::new(DOWNLOADS)),
            full: AtomicBool::new(false),
            room: |space| !space.full(),
        })
    }

    /// Lets other sources that have a song supply its file, and writes down how the sources do.
    pub fn with_suppliers(mut self, suppliers: Arc<dyn Suppliers>) -> Self {
        self.suppliers = Some(suppliers);
        self
    }

    /// Replaces the rule for when there is room to download, so a test needn't fill a drive.
    #[doc(hidden)]
    pub fn with_room(mut self, room: fn(Space) -> bool) -> Self {
        self.room = room;
        self
    }

    /// Whether the drive has room for another download. What is already here keeps playing.
    async fn has_room(&self) -> bool {
        let full = storage::space(self.roots.output())
            .await
            .is_some_and(|space| !(self.room)(space));
        if self.full.swap(full, Ordering::Relaxed) != full {
            eprintln!("{}", if full {
                "The music drive is almost full: downloads are paused until there is more space"
            } else {
                "The music drive has room again: downloads continue"
            });
        }
        !full
    }

    /// Work until stopped. Shutdown requests cancel HTTP and audio work,
    /// requeue owned jobs, and drain the child processes before returning.
    pub async fn run(&self, pool: &PgPool, mut stop: watch::Receiver<bool>) -> Result<()> {
        // One failing lane winds the others down the same way a shutdown does.
        let (halt, halted) = watch::channel(*stop.borrow());
        let (wake, woken) = watch::channel(());
        let lanes = join_all((0..LANES).map(|n| {
            let lane = self.lane(pool, if n == 0 { POLL } else { IDLE }, halted.clone(), woken.clone());
            async {
                let result = lane.await;
                if result.is_err() {
                    halt.send_replace(true);
                }
                result
            }
        }));
        let work = async { 
            tokio::join!(
                lanes,
                self.upkeep(pool, halted.clone()),
                self.covers(pool, halted.clone()),
                self.videos(pool, halted.clone(), woken.clone()),
                self.swaps(pool, halted.clone(), woken.clone())
            )
            .0
        };
        let relay = async {
            stopped(&mut stop).await;
            halt.send_replace(true);
            std::future::pending::<()>().await;
        };
        tokio::select! {
            results = work => results.into_iter().collect(),
            _ = async { tokio::join!(relay, listen(pool, &wake)) } => Ok(()),
        }
    }

    async fn lane(
        &self,
        pool: &PgPool,
        idle: Duration,
        mut stop: watch::Receiver<bool>,
        mut woken: watch::Receiver<()>,
    ) -> Result<()> {
        let mut failed = 0;
        loop {
            // Seen before looking, so a song queued while looking still wakes this lane.
            woken.borrow_and_update();
            let outcome = match self.run_one(pool, &mut stop).await {
                Ok(outcome) => outcome,
                // A slow or restarting database is no reason to stop. The lease gives back a song that was under way.
                Err(reason) if failed < TRIES => {
                    failed += 1;
                    eprintln!("A download lane had a problem and tries again: {reason:#}");
                    tokio::select! {
                        _ = stopped(&mut stop) => return Ok(()),
                        _ = sleep(POLL * failed) => continue,
                    }
                }
                Err(reason) => return Err(reason),
            };
            failed = 0;
            match outcome {
                RunOutcome::Stopped => return Ok(()),
                RunOutcome::Empty => {
                    tokio::select! {
                        _ = stopped(&mut stop) => return Ok(()),
                        _ = woken.changed() => {}
                        _ = sleep(idle) => {}
                    }
                }
                _ => tokio::task::yield_now().await,
            }
        }
    }

    /// Admit existing explicit requests and process at most one claim.
    /// A returned error may have an unknown database commit outcome.
    pub async fn run_one(
        &self,
        pool: &PgPool,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<RunOutcome> {
        if *stop.borrow() {
            return Ok(RunOutcome::Stopped);
        }
        // Claimed only once it can start, so the most wanted song always goes next.
        let slot = tokio::select! {
            slot = self.downloads.clone().acquire_owned() => slot?,
            _ = stopped(stop) => return Ok(RunOutcome::Stopped),
        };
        if !self.has_room().await {
            return Ok(RunOutcome::Empty);
        }
        database(db::admit(pool)).await?;
        if *stop.borrow() {
            return Ok(RunOutcome::Stopped);
        }
        let mut claim = match database(db::claim(pool)).await? {
            db::Claimed::None => return Ok(RunOutcome::Empty),
            db::Claimed::Cancelled(id) => {
                self.publish(pool, &id).await;
                return Ok(RunOutcome::Settled);
            }
            db::Claimed::Job(claim) => claim,
        };
        self.publish(pool, &claim.snapshot.track_id).await;
        if *stop.borrow() {
            self.settle_failure(pool, &claim, Failure::cancelled(), stop)
                .await?;
            return Ok(RunOutcome::Stopped);
        }
        let mut trail = Trail::default();
        let outcome = self.process(pool, &mut claim, Some(slot), stop, &mut trail).await;
        match outcome {
            Ok(Some(prepared)) => {
                if *stop.borrow() {
                    prepared.remove();
                    self.settle_failure(pool, &claim, Failure::cancelled(), stop)
                        .await?;
                    return Ok(RunOutcome::Stopped);
                }
                if !prepared.unchanged()
                    || prepared
                        .original
                        .as_ref()
                        .is_some_and(|o| !o.unchanged(&self.roots))
                {
                    prepared.remove();
                    self.settle_failure(
                        pool,
                        &claim,
                        Failure::review("The acquired file changed before finalization."),
                        stop,
                    )
                    .await?;
                    return Ok(RunOutcome::Settled);
                }
                match database(db::finish(pool, &claim, &prepared, self.sent_by(&trail))).await {
                    Ok(db::Finish::Committed) => {
                        self.publish(pool, &claim.snapshot.track_id).await;
                        self.settled(&claim.snapshot.track_id, &trail, Some(&prepared)).await;
                        Ok(RunOutcome::Settled)
                    }
                    Ok(db::Finish::Stale) => {
                        prepared.remove();
                        Ok(RunOutcome::Stale)
                    }
                    Ok(db::Finish::ExistingConflict) => {
                        prepared.remove();
                        self.settle_failure(pool, &claim, Failure::review(
                            "An existing-library recording may match; review it before acquiring another copy.",
                        ), stop).await?;
                        Ok(RunOutcome::Settled)
                    }
                    // A failed or timed-out commit may have succeeded. Leave the
                    // unique file in place; `tidy` deletes it later if no song uses it.
                    Err(error) => Err(error),
                }
            }
            Ok(None) => Ok(RunOutcome::Stale),
            Err(failure) => {
                let failure = if *stop.borrow() {
                    Failure::cancelled()
                } else {
                    failure
                };
                let stopped = failure.kind == FailureKind::Cancelled;
                self.settle_failure(pool, &claim, failure, stop).await?;
                Ok(if stopped {
                    RunOutcome::Stopped
                } else {
                    RunOutcome::Settled
                })
            }
        }
    }

    /// The name of the plugin that sent the song: another source of the plan, or the song's own.
    fn sent_by<'a>(&'a self, trail: &'a Trail) -> Option<&'a str> {
        let at = trail.taken.as_ref().and_then(|taken| taken.at);
        match (at, &trail.plan) {
            (Some(at), Some(plan)) => plan.offers.get(at).map(|offer| offer.name.as_str()),
            _ => self.songs.as_ref().map(Songs::name),
        }
    }

    async fn process(
        &self,
        pool: &PgPool,
        claim: &mut db::Claim,
        mut slot: Option<OwnedSemaphorePermit>,
        stop: &mut watch::Receiver<bool>,
        trail: &mut Trail,
    ) -> std::result::Result<Option<media::Prepared>, Failure> {
        let mut identity = claim.snapshot.identity()?;
        if self.require_library_index {
            match self
                .wait_with_lease(pool, claim, stop, self.library_ready())
                .await?
            {
                Some(true) => {}
                Some(false) => {
                    return Err(Failure::wait("Waiting for the existing-library index."))
                }
                None => return Ok(None),
            }
        }
        if !database(db::stage(
            pool,
            claim,
            "searching",
            "Checking the authorized provider",
            0.1,
        ))
        .await
        .map_err(|_| Failure::retry("The acquisition database is unavailable."))?
        {
            return Ok(None);
        }
        self.publish(pool, &claim.snapshot.track_id).await;
        if identity.video_id.is_some() {
            *trail = match self.look_around(pool, claim, stop).await? {
                Some(trail) => trail,
                None => return Ok(None),
            };
            loop {
                let Some(input) = self.fetch_next(pool, claim, &mut slot, stop, trail).await? else {
                    return Ok(None);
                };
                // Another upload may have taken over.
                identity = claim.snapshot.identity()?;
                match self.validate(pool, claim, slot.take(), input, identity, stop).await {
                    Err(failure) if failure.kind != FailureKind::Cancelled => {
                        self.settled(&claim.snapshot.track_id, trail, None).await;
                        if !trail.goes_on() {
                            return Err(trail.failure.take().unwrap_or(failure));
                        }
                        if trail.plan.as_ref().zip(trail.taken.as_ref()).is_some_and(|(plan, taken)| plan.own == taken.at) {
                            trail.failure = Some(failure);
                        }
                    }
                    done => return done,
                }
            }
        }
        let provider = self.provider.as_ref().ok_or_else(|| {
            Failure::review("No authorized acquisition source is configured.")
        })?;
        let input = match self
            .wait_with_lease(pool, claim, stop, provider.imported(&identity))
            .await?
        {
            Some(candidate) => media::Input::Imported(candidate?),
            None => return Ok(None),
        };
        trail.taken = Some(Taken { source: "lidarr".into(), ..Taken::default() });
        self.validate(pool, claim, slot, input, identity, stop).await
    }

    /// Checks what arrived and makes it a file that Mint can play.
    async fn validate(
        &self,
        pool: &PgPool,
        claim: &db::Claim,
        slot: Option<OwnedSemaphorePermit>,
        input: media::Input,
        identity: Identity,
        stop: &mut watch::Receiver<bool>,
    ) -> std::result::Result<Option<media::Prepared>, Failure> {
        // Importing is local work: let the next song start downloading.
        drop(slot);
        if !database(db::stage(
            pool,
            claim,
            "importing",
            "Validating and copying authorized audio",
            0.5,
        ))
        .await
        .map_err(|_| Failure::retry("The acquisition database is unavailable."))?
        {
            return Ok(None);
        }
        self.publish(pool, &claim.snapshot.track_id).await;
        let roots = self.roots.clone();
        let tools = self.tools.clone();
        let limits = self.limits.clone();
        let token = claim.token.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let mut task = tokio::task::spawn_blocking(move || {
            media::prepare(
                &roots,
                input,
                &identity,
                &token,
                &tools,
                &limits,
                &worker_cancel,
            )
        });
        loop {
            tokio::select! {
                result = &mut task => {
                    let prepared = result.map_err(|_| Failure::review("Audio validation failed."))??;
                    if *stop.borrow() {
                        prepared.remove();
                        return Err(Failure::cancelled());
                    }
                    if self.require_library_index {
                        match self.wait_with_lease(pool, claim, stop, self.library_ready()).await? {
                            Some(true) => {}
                            Some(false) => {
                                prepared.remove();
                                return Err(Failure::wait("Waiting for the existing-library index."));
                            }
                            None => {
                                prepared.remove();
                                return Ok(None);
                            }
                        }
                    }
                    if !database(db::stage(pool, claim, "tagging", "Finalizing validated audio", 0.9))
                        .await.map_err(|_| Failure::retry("The acquisition database is unavailable."))?
                    {
                        prepared.remove();
                        return Ok(None);
                    }
                    if *stop.borrow() {
                        prepared.remove();
                        return Err(Failure::cancelled());
                    }
                    self.publish(pool, &claim.snapshot.track_id).await;
                    return Ok(Some(prepared));
                }
                _ = stopped(stop) => {
                    cancel.store(true, Ordering::Release);
                    if let Ok(Ok(prepared)) = task.await { prepared.remove(); }
                    return Err(Failure::cancelled());
                }
                _ = sleep(HEARTBEAT) => {
                    let owned = database(db::renew(pool, claim)).await
                        .map_err(|_| Failure::retry("The acquisition lease could not be renewed."));
                    if !matches!(owned, Ok(true)) {
                        cancel.store(true, Ordering::Release);
                        if let Ok(Ok(prepared)) = task.await { prepared.remove(); }
                        return match owned { Ok(false) => Ok(None), Err(error) => Err(error), Ok(true) => unreachable!() };
                    }
                }
            }
        }
    }

    /// Asks who else has the song, if somebody might. None once the lease is lost.
    async fn look_around(
        &self,
        pool: &PgPool,
        claim: &db::Claim,
        stop: &mut watch::Receiver<bool>,
    ) -> std::result::Result<Option<Trail>, Failure> {
        let (Some(suppliers), Some(own)) = (&self.suppliers, &self.songs) else {
            return Ok(Some(Trail::default()));
        };
        let snapshot = &claim.snapshot;
        let wanted = Wanted {
            track: snapshot.track_id.clone(),
            source: own.source().0,
            item: snapshot.video_id.clone().unwrap_or_default(),
            quality: Default::default(),
            song: import_resolution::ImportMetadata {
                title: snapshot.title.clone(),
                artists: import_resolution::credited(&snapshot.artist),
                album: snapshot.album.clone(),
                duration_ms: snapshot.duration.and_then(|seconds| seconds.checked_mul(1000)),
                isrc: None,
            },
            // Unknown, it stays clean for a member who wants only clean songs.
            explicit: sqlx::query_scalar(
                "select coalesce(explicit, case when exists(select 1 from user_tracks m join users u on u.id=m.user_id
                   where m.track_id=t.id and u.clean_only) then false end) from tracks t where id=$1::uuid",
            )
            .bind(&snapshot.track_id)
            .fetch_one(pool)
            .await
            .unwrap_or_default(),
        };
        let plan = self.wait_with_lease(pool, claim, stop, suppliers.compare(&wanted)).await?;
        Ok(plan.map(|plan| Trail { wanted: Some(wanted), plan, ..Trail::default() }))
    }

    /// The song's file from the next source in the plan, or from its own when there is none.
    async fn fetch_next(
        &self,
        pool: &PgPool,
        claim: &mut db::Claim,
        slot: &mut Option<OwnedSemaphorePermit>,
        stop: &mut watch::Receiver<bool>,
        trail: &mut Trail,
    ) -> std::result::Result<Option<media::Input>, Failure> {
        loop {
            let at = trail.plan.as_ref().map(|plan| plan.order.get(trail.next).copied());
            trail.next += 1;
            let other = match at {
                None => None,
                Some(Some(at)) if trail.plan.as_ref().is_some_and(|plan| plan.own == Some(at)) => None,
                Some(Some(at)) => Some(at),
                Some(None) => {
                    return Err(trail.failure.take().unwrap_or(if trail.next > 1 {
                        Failure::retry("No source could send this song.")
                    } else {
                        Failure::review("No source that is switched on has this song.")
                    }));
                }
            };
            trail.taken = Some(Taken {
                at: at.flatten(),
                source: self.songs.as_ref().map(|own| own.source().0).unwrap_or_default(),
                ..Taken::default()
            });
            let fetched = match other {
                Some(at) => self.fetch_other(pool, claim, slot, stop, trail, at).await.map(|supplied| {
                    supplied.map(|Supplied { file, bytes, start_ms, fetch_ms }| {
                        (media::Input::Supplied { file, bytes }, None, start_ms, fetch_ms)
                    })
                }),
                None => self.fetch(pool, claim, slot, stop).await.map(|downloaded| {
                    downloaded.map(|download::DownloadedAudio { file, bytes, worker, start_ms, fetch_ms }| {
                        (media::Input::Downloaded { file, bytes }, worker, start_ms, fetch_ms)
                    })
                }),
            };
            match fetched {
                Ok(Some((input, worker, start_ms, fetch_ms))) => {
                    if let Some(taken) = &mut trail.taken {
                        (taken.start_ms, taken.fetch_ms) = (start_ms, fetch_ms);
                        taken.worker = taken.worker.take().or(worker);
                    }
                    return Ok(Some(input));
                }
                Ok(None) => return Ok(None),
                Err(failure) if failure.kind == FailureKind::Cancelled => return Err(failure),
                Err(failure) => {
                    // A song that only waits for its plugin hasn't failed there.
                    if trail.plan.is_some() || failure.kind != FailureKind::Wait {
                        self.settled(&claim.snapshot.track_id, trail, None).await;
                    }
                    if other.is_none() {
                        trail.failure = Some(failure);
                    }
                    if trail.plan.is_none() {
                        return Err(trail.failure.take().unwrap_or(Failure::retry("No source could send this song.")));
                    }
                }
            }
        }
    }

    /// The same song from another source than its own.
    async fn fetch_other(
        &self,
        pool: &PgPool,
        claim: &db::Claim,
        slot: &mut Option<OwnedSemaphorePermit>,
        stop: &mut watch::Receiver<bool>,
        trail: &mut Trail,
        at: usize,
    ) -> std::result::Result<Option<Supplied>, Failure> {
        let gone = || Failure::retry("Another source couldn’t send this song.");
        let (Some(suppliers), Some(wanted), Some(plan)) = (&self.suppliers, &trail.wanted, &trail.plan) else {
            return Err(gone());
        };
        let offer = plan.offers.get(at).ok_or_else(gone)?;
        trail.taken = Some(Taken { at: Some(at), source: offer.source.clone(), worker: offer.volunteer.clone(), ..Taken::default() });
        if slot.is_none() {
            match self.wait_with_lease(pool, claim, stop, self.downloads.clone().acquire_owned()).await? {
                Some(free) => *slot = free.ok(),
                None => return Ok(None),
            }
        }
        let detail = match offer.volunteer {
            Some(_) => format!("Downloading from {} on a volunteer’s computer", offer.name),
            None => format!("Downloading from {}", offer.name),
        };
        let latest = Arc::new(std::sync::Mutex::new(None::<Progress>));
        let sink = latest.clone();
        let progress = Arc::new(move |progress| {
            if let Ok(mut latest) = sink.lock() {
                *latest = Some(progress);
            }
        });
        let supplied = self
            .reporting(pool, claim, stop, &detail, &latest, suppliers.download(wanted, plan, at, progress))
            .await?;
        Ok(match supplied {
            Some(supplied) => Some(supplied.map_err(|_| gone())?),
            None => None,
        })
    }

    async fn settled(&self, track: &str, trail: &Trail, prepared: Option<&media::Prepared>) {
        let (Some(suppliers), Some(taken)) = (&self.suppliers, &trail.taken) else {
            return;
        };
        let outcome = Outcome {
            track,
            plan: trail.plan.as_ref(),
            at: taken.at,
            source: &taken.source,
            worker: taken.worker.as_deref(),
            start_ms: taken.start_ms,
            fetch_ms: taken.fetch_ms,
            saved: prepared.map(|prepared| (&prepared.quality, prepared.duration)),
            picked: trail.picked,
        };
        if timeout(DB_TIMEOUT, suppliers.settled(outcome)).await.is_err() {
            eprintln!("The figures of a source could not be written down in time");
        }
    }

    /// Downloads the pinned video. An upload the source won't play gives way to the next one of the
    /// same recording.
    async fn fetch(
        &self,
        pool: &PgPool,
        claim: &mut db::Claim,
        slot: &mut Option<OwnedSemaphorePermit>,
        stop: &mut watch::Receiver<bool>,
    ) -> std::result::Result<Option<download::DownloadedAudio>, Failure> {
        let provider = self
            .songs
            .as_ref()
            .ok_or_else(|| Failure::review("No plugin here downloads songs."))?;
        let mut refused: Vec<String> = Vec::new();
        let mut first = None;
        loop {
            // Given up while asking the catalog, so a slow search never holds back a download.
            if slot.is_none() {
                let free = self.downloads.clone().acquire_owned();
                match self.wait_with_lease(pool, claim, stop, free).await? {
                    Some(free) => *slot = free.ok(),
                    None => return Ok(None),
                }
            }
            let video_id = claim.snapshot.video_id.clone().unwrap_or_default();
            let error = match self
                .volunteer_download(pool, claim, stop, provider, &video_id)
                .await?
            {
                volunteer::Handoff::Audio(audio) => return Ok(Some(audio)),
                volunteer::Handoff::Stale => return Ok(None),
                volunteer::Handoff::Local => match self
                    .download_song(pool, claim, stop, provider, &video_id)
                    .await?
                {
                    Some(Ok(downloaded)) => return Ok(Some(downloaded)),
                    Some(Err(error)) => error,
                    None => return Ok(None),
                },
            };
            let unplayable = matches!(
                error,
                DownloadError::AgeRestricted
                    | DownloadError::Unavailable
                    | DownloadError::Unplayable
                    | DownloadError::NoAudioFormat
            );
            refused.push(video_id);
            let first = *first.get_or_insert(error);
            let source = claim.snapshot.source();
            let (true, true, Some(source)) = (unplayable, refused.len() < 4, source) else {
                return Err(Self::download_failure(provider, error).await);
            };
            *slot = None;
            let Some(mut found) = self.other_uploads(pool, claim, stop, &source).await? else {
                return Ok(None);
            };
            found.retain(|source| !refused.contains(&source.video_id));
            if !self.repin(pool, claim, &found).await? {
                return Err(Self::failure(provider.name(), provider.id(), first));
            }
        }
    }

    /// None once the lease is lost; empty when there is nothing else to try.
    async fn other_uploads(
        &self,
        pool: &PgPool,
        claim: &db::Claim,
        stop: &mut watch::Receiver<bool>,
        source: &PinnedSong,
    ) -> std::result::Result<Option<Vec<PinnedSong>>, Failure> {
        let Some(origin) = self.catalog.as_deref() else {
            return Ok(Some(Vec::new()));
        };
        let clean = db::keep_clean(pool, &claim.snapshot.track_id).await;
        let search = timeout(
            CATALOG_TIMEOUT,
            import_resolution::other_uploads(origin, source, SAME_LENGTH, clean),
        );
        Ok(self
            .wait_with_lease(pool, claim, stop, search)
            .await?
            .map(std::result::Result::unwrap_or_default))
    }

    async fn repin(
        &self,
        pool: &PgPool,
        claim: &mut db::Claim,
        sources: &[PinnedSong],
    ) -> std::result::Result<bool, Failure> {
        if sources.is_empty() {
            return Ok(false);
        }
        database(db::repin(pool, claim, sources))
            .await
            .map_err(|_| Failure::retry("The acquisition database is unavailable."))
    }

    /// A song has few attempts, and none of them goes to a plugin that is down: the song waits.
    async fn download_failure(provider: &Songs, error: DownloadError) -> Failure {
        let failure = Self::failure(provider.name(), provider.id(), error);
        if failure.kind == FailureKind::Retry && !provider.answers().await {
            return Failure::wait(format!("Waiting for {}.", provider.name()));
        }
        failure
    }

    /// What went wrong, in the words of the plugin `name` with the id `id`.
    fn failure(name: &str, id: &str, error: DownloadError) -> Failure {
        match error {
            DownloadError::AgeRestricted => Failure::review(format!(
                "{name} only gives this song to signed-in adults. Try another version, or ask an administrator to sign in with `mint plugins login {id}`."
            )),
            DownloadError::Live => Failure::review("This is a live stream, so there is no song to save."),
            DownloadError::Unavailable | DownloadError::Unplayable | DownloadError::NoAudioFormat => {
                Failure::review(format!("{name} has no audio for this song, or doesn’t allow it here."))
            }
            DownloadError::TooLarge => {
                Failure::review("The selected audio exceeds the import size limit.")
            }
            DownloadError::InvalidVideoId | DownloadError::InvalidConfig(_) => {
                Failure::review(format!("{name} had no audio that Mint can use."))
            }
            // Also what is shown once the retries run out, so none of these promise another one.
            DownloadError::BotCheck | DownloadError::RateLimited => {
                Failure::retry(format!("{name} is limiting downloads from this server."))
            }
            DownloadError::Forbidden => Failure::retry(format!("{name} refused to send the audio.")),
            DownloadError::Timeout | DownloadError::Transport | DownloadError::Http(_) => {
                Failure::retry(format!("{name} could not be reached."))
            }
            DownloadError::YtDlpMissing | DownloadError::YtDlpFailed => {
                Failure::retry(format!("{name} could not download this song."))
            }
            DownloadError::InvalidResponse | DownloadError::LengthMismatch | DownloadError::Io => {
                Failure::retry(format!("The audio from {name} arrived incomplete."))
            }
        }
    }

    /// Download while renewing the lease and reporting byte progress. The
    /// track stays in the `searching` stage, which every acquisition fence
    /// recognizes; only its detail and progress change.
    async fn download_song(
        &self,
        pool: &PgPool,
        claim: &db::Claim,
        stop: &mut watch::Receiver<bool>,
        provider: &Songs,
        video_id: &str,
    ) -> std::result::Result<
        Option<std::result::Result<download::DownloadedAudio, DownloadError>>,
        Failure,
    > {
        let latest = Arc::new(std::sync::Mutex::new(None::<Progress>));
        let sink = latest.clone();
        let future = provider.download(
            video_id,
            self.limits.max_input_bytes.min(MAX_BYTES),
            Some(Arc::new(move |progress| {
                if let Ok(mut latest) = sink.lock() {
                    *latest = Some(progress);
                }
            })),
        );
        self.reporting(pool, claim, stop, &format!("Downloading from {}", provider.name()), &latest, future).await
    }

    /// Waits for a download while renewing the lease and reporting its progress. None once the lease
    /// is lost.
    async fn reporting<T>(
        &self,
        pool: &PgPool,
        claim: &db::Claim,
        stop: &mut watch::Receiver<bool>,
        detail: &str,
        latest: &std::sync::Mutex<Option<Progress>>,
        future: impl Future<Output = T>,
    ) -> std::result::Result<Option<T>, Failure> {
        const START: f32 = 0.1;
        const END: f32 = 0.45;
        if !database(db::stage(
            pool,
            claim,
            "searching",
            detail,
            START,
        ))
        .await
        .map_err(|_| Failure::retry("The acquisition database is unavailable."))?
        {
            return Ok(None);
        }
        self.publish(pool, &claim.snapshot.track_id).await;
        tokio::pin!(future);
        let mut renew = tokio::time::Instant::now() + HEARTBEAT;
        let mut reported = START;
        loop {
            tokio::select! {
                value = &mut future => return Ok(Some(value)),
                _ = stopped(stop) => return Err(Failure::cancelled()),
                _ = sleep(PROGRESS) => {
                    let fraction = latest
                        .lock()
                        .ok()
                        .and_then(|p| *p)
                        .and_then(|p| p.total.filter(|t| *t > 0).map(|t| p.downloaded as f32 / t as f32));
                    let progress = START + (END - START) * fraction.unwrap_or(0.0).clamp(0.0, 1.0);
                    if progress - reported >= 0.01 {
                        reported = progress;
                        match database(db::stage(
                            pool,
                            claim,
                            "searching",
                            detail,
                            progress,
                        ))
                        .await
                        {
                            Ok(true) => self.publish(pool, &claim.snapshot.track_id).await,
                            Ok(false) => return Ok(None),
                            Err(_) => return Err(Failure::retry("The acquisition database is unavailable.")),
                        }
                    }
                    if tokio::time::Instant::now() >= renew {
                        renew = tokio::time::Instant::now() + HEARTBEAT;
                        match database(db::renew(pool, claim)).await {
                            Ok(true) => {}
                            Ok(false) => return Ok(None),
                            Err(_) => return Err(Failure::retry("The acquisition lease could not be renewed.")),
                        }
                    }
                }
            }
        }
    }

    async fn wait_with_lease<T>(
        &self,
        pool: &PgPool,
        claim: &db::Claim,
        stop: &mut watch::Receiver<bool>,
        future: impl Future<Output = T>,
    ) -> std::result::Result<Option<T>, Failure> {
        tokio::pin!(future);
        loop {
            tokio::select! {
                value = &mut future => return Ok(Some(value)),
                _ = stopped(stop) => return Err(Failure::cancelled()),
                _ = sleep(HEARTBEAT) => {
                    match database(db::renew(pool, claim)).await {
                        Ok(true) => {}
                        Ok(false) => return Ok(None),
                        Err(_) => return Err(Failure::retry("The acquisition lease could not be renewed.")),
                    }
                }
            }
        }
    }

    async fn settle_failure(
        &self,
        pool: &PgPool,
        claim: &db::Claim,
        failure: Failure,
        stop: &watch::Receiver<bool>,
    ) -> Result<()> {
        let terminal = failure.kind != FailureKind::Cancelled
            && failure.kind != FailureKind::Wait
            && (failure.kind != FailureKind::Retry || claim.attempt >= self.max_attempts);
        let original = if terminal {
            if let Some(path) = claim.snapshot.original_path.clone() {
                let roots = self.roots.clone();
                let tools = self.tools.clone();
                let limits = self.limits.clone();
                let cancel = Arc::new(AtomicBool::new(false));
                let worker_cancel = cancel.clone();
                let mut task = tokio::task::spawn_blocking(move || {
                    media::original(&roots, &path, &tools, &limits, &worker_cancel)
                });
                let mut stop = stop.clone();
                loop {
                    tokio::select! {
                        result = &mut task => break result.ok().and_then(Result::ok)
                            .filter(|o| o.unchanged(&self.roots)),
                        _ = stopped(&mut stop) => {
                            cancel.store(true, Ordering::Release);
                            let _ = task.await;
                            break None;
                        }
                        _ = sleep(HEARTBEAT) => {
                            if !matches!(database(db::renew(pool, claim)).await, Ok(true)) {
                                cancel.store(true, Ordering::Release);
                                let _ = task.await;
                                return Ok(());
                            }
                        }
                    }
                }
            } else {
                None
            }
        } else {
            None
        };
        let changed = database(db::fail(
            pool,
            claim,
            failure,
            self.max_attempts,
            original.as_ref(),
        ))
        .await?;
        if changed {
            self.publish(pool, &claim.snapshot.track_id).await;
        }
        Ok(())
    }

    async fn library_ready(&self) -> bool {
        let Some(client) = &self.redis else {
            return false;
        };
        let Some(mut connection) = connect_redis(client).await else {
            return false;
        };
        let result = timeout(REDIS_TIMEOUT, redis::Script::new(
            "local n=redis.call('STRLEN',KEYS[1]); if n>16384 then return false end; return redis.call('GET',KEYS[1])",
        ).key("mint:library-index").invoke_async::<Option<String>>(&mut connection)).await;
        result
            .ok()
            .and_then(Result::ok)
            .flatten()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| v.get("state").and_then(Value::as_str).map(str::to_owned))
            .is_some_and(|state| state == "ready")
    }

    async fn publish(&self, pool: &PgPool, id: &str) {
        let Some(client) = &self.redis else { return };
        let Some(mut connection) = connect_redis(client).await else {
            return;
        };
        let view = timeout(DB_TIMEOUT, sqlx::query_scalar::<_, String>(
            "select jsonb_build_object('type','track','data',jsonb_build_object(
               'id',id::text,'title',title,'artist',artist,'album',album,'year',year,
               'durationSec',duration_sec,'stage',stage,'progress',progress,'detail',detail,'source',source,
               'artworkUrl',case when coalesce(existing_library_key,'')<>'' or coalesce(artwork_url,'')<>''
                 or coalesce(youtube_video_id,'')<>'' or coalesce(mb_release_group_id,'')<>''
                 then '/api/artwork/'||id::text else '' end,
               'youtubeVideoId',youtube_video_id,
               'updatedAt',to_char(updated_at at time zone 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')))::text
             from tracks where id=$1::uuid
             and octet_length(title)+octet_length(artist)+coalesce(octet_length(album),0)
               +coalesce(octet_length(detail),0)+coalesce(octet_length(youtube_video_id),0) <= 131072",
        ).bind(id).fetch_optional(pool)).await.ok().and_then(Result::ok).flatten();
        if let Some(view) = view {
            let _ = timeout(
                REDIS_TIMEOUT,
                redis::cmd("PUBLISH")
                    .arg("mint:public")
                    .arg(view)
                    .query_async::<i64>(&mut connection),
            )
            .await;
        }
    }
}

/// One scheduler iteration, useful for supervision and isolated tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Empty,
    Settled,
    Stale,
    Stopped,
}

fn redis_client(value: &str) -> Result<redis::Client> {
    let url = Url::parse(value).map_err(|_| anyhow!("Invalid acquisition Redis configuration"))?;
    let db = url.path().strip_prefix('/').unwrap_or(url.path());
    if !matches!(url.scheme(), "redis" | "rediss")
        || url.host_str().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || (!url.username().is_empty() && url.password().is_none())
        || !db.bytes().all(|c| c.is_ascii_digit())
        || (!db.is_empty() && db.parse::<u32>().is_err())
    {
        bail!("Invalid acquisition Redis configuration");
    }
    redis::Client::open(value).map_err(|_| anyhow!("Invalid acquisition Redis configuration"))
}

async fn connect_redis(client: &redis::Client) -> Option<redis::aio::MultiplexedConnection> {
    let config = AsyncConnectionConfig::new()
        .set_connection_timeout(Some(REDIS_TIMEOUT))
        .set_response_timeout(Some(REDIS_TIMEOUT));
    timeout(
        REDIS_TIMEOUT,
        client.get_multiplexed_async_connection_with_config(&config),
    )
    .await
    .ok()?
    .ok()
}

async fn database<T>(operation: impl Future<Output = Result<T>>) -> Result<T> {
    timeout(DB_TIMEOUT, operation)
        .await
        .map_err(|_| anyhow!("Acquisition database timed out; outcome may be unknown"))?
        .map_err(|reason| reason.context("Acquisition database failed; outcome may be unknown"))
}

/// Wakes idle lanes as soon as a song is queued. Best effort: without it the first still looks every
/// [`POLL`].
async fn listen(pool: &PgPool, wake: &watch::Sender<()>) {
    loop {
        if let Ok(mut queued) = PgListener::connect_with(pool).await {
            if queued.listen(db::QUEUED).await.is_ok() {
                while queued.recv().await.is_ok() {
                    wake.send_replace(());
                }
            }
        }
        sleep(Duration::from_secs(30)).await;
    }
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    if stop.wait_for(|requested| *requested).await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    pub(crate) track_id: String,
    title: String,
    artist: String,
    album: Option<String>,
    duration: Option<i32>,
    recording_id: Option<String>,
    release_group_id: Option<String>,
    artist_id: Option<String>,
    video_id: Option<String>,
    original_path: Option<String>,
    file_path: Option<String>,
    source_snapshot: Option<Value>,
    catalog_key: Option<String>,
    source: Option<String>,
}

/// Where one song is being fetched from, and what was tried.
#[derive(Default)]
struct Trail {
    wanted: Option<Wanted>,
    plan: Option<Plan>,
    /// The next place in the plan's order.
    next: usize,
    taken: Option<Taken>,
    /// Why the song's own source failed, which says more than another one's trouble.
    failure: Option<Failure>,
    /// Somebody picked this very version.
    picked: bool,
}

#[derive(Default)]
struct Taken {
    at: Option<usize>,
    source: String,
    worker: Option<String>,
    start_ms: u64,
    fetch_ms: u64,
}

impl Trail {
    fn goes_on(&self) -> bool {
        self.plan.as_ref().is_some_and(|plan| self.next < plan.order.len())
    }
}

pub(crate) struct Identity {
    track_id: String,
    title: String,
    artist: String,
    album: String,
    duration: i32,
    recording_id: String,
    release_group_id: String,
    artist_id: String,
    original_path: Option<String>,
    video_id: Option<String>,
}

impl Identity {
    fn pinned(track_id: &str, source: PinnedSong) -> Self {
        Self {
            track_id: track_id.to_owned(),
            title: source.title,
            artist: source.artist,
            album: source.album.unwrap_or_default(),
            duration: source.duration,
            recording_id: String::new(),
            release_group_id: String::new(),
            artist_id: String::new(),
            original_path: None,
            video_id: Some(source.video_id),
        }
    }
}

impl Snapshot {
    fn source(&self) -> Option<PinnedSong> {
        PinnedSong::from_snapshot(self.source_snapshot.as_ref()?)
    }

    fn identity(&self) -> std::result::Result<Identity, Failure> {
        if self.video_id.is_some() {
            let source = self
                .source_snapshot
                .as_ref()
                .and_then(PinnedSong::from_snapshot)
                .filter(|source| {
                    self.video_id.as_deref() == Some(source.video_id.as_str())
                        && self.catalog_key.as_deref() == Some(source.catalog_key().as_str())
                        && self.source.as_deref() == Some("cobalt")
                        && self.title == source.title
                        && self.artist == source.artist
                        && self.album == source.album
                        && self.duration == Some(source.duration)
                        && self.recording_id.is_none()
                        && self.release_group_id.is_none()
                        && self.artist_id.is_none()
                        && self.original_path.is_none()
                        && self.file_path.is_none()
                })
                .ok_or_else(|| {
                    Failure::review(
                        "The pinned audio source is not verified; no substitute was selected.",
                    )
                })?;
            return Ok(Identity::pinned(&self.track_id, source));
        }
        if self.source_snapshot.is_some() {
            return Err(Failure::review(
                "The acquisition source evidence conflicts with the request.",
            ));
        }
        if self.file_path.is_some() && self.original_path.is_none() {
            return Err(Failure::review(
                "The existing acquired file must be reviewed before replacement.",
            ));
        }
        let valid_text = |text: &str| {
            !text.trim().is_empty() && text.len() <= 1000 && !text.chars().any(char::is_control)
        };
        let album = self.album.as_ref().filter(|v| valid_text(v));
        let duration = self.duration.filter(|v| (1..=7200).contains(v));
        let recording = self.recording_id.as_ref().filter(|v| valid_uuid(v));
        let release = self.release_group_id.as_ref().filter(|v| valid_uuid(v));
        let artist_id = self.artist_id.as_ref().filter(|v| valid_uuid(v));
        if !valid_text(&self.title)
            || !valid_text(&self.artist)
            || album.is_none()
            || duration.is_none()
            || recording.is_none()
            || release.is_none()
            || artist_id.is_none()
        {
            return Err(Failure::review(
                "A verified artist, recording, album and duration are required; review this request.",
            ));
        }
        Ok(Identity {
            track_id: self.track_id.clone(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: album.expect("checked").clone(),
            duration: duration.expect("checked"),
            recording_id: recording.expect("checked").to_ascii_lowercase(),
            release_group_id: release.expect("checked").to_ascii_lowercase(),
            artist_id: artist_id.expect("checked").to_ascii_lowercase(),
            original_path: self.original_path.clone(),
            video_id: None,
        })
    }
}

fn valid_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailureKind {
    Retry,
    Wait,
    Review,
    KeepOriginal,
    Cancelled,
}

#[derive(Debug)]
struct Failure {
    kind: FailureKind,
    message: Cow<'static, str>,
}

impl Failure {
    fn retry(message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            kind: FailureKind::Retry,
            message: message.into(),
        }
    }
    fn wait(message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            kind: FailureKind::Wait,
            message: message.into(),
        }
    }
    fn review(message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            kind: FailureKind::Review,
            message: message.into(),
        }
    }
    fn keep_original(message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            kind: FailureKind::KeepOriginal,
            message: message.into(),
        }
    }
    fn cancelled() -> Self {
        Self {
            kind: FailureKind::Cancelled,
            message: "Acquisition paused.".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_require_complete_shape() {
        assert!(valid_uuid("00000000-0000-4000-8000-000000000001"));
        assert!(!valid_uuid("00000000-0000-4000-8000-00000000000g"));
        assert!(!valid_uuid("00000000/0000-4000-8000-000000000001"));
    }

    #[test]
    fn combined_youtube_errors_retry_unless_definitive() {
        use DownloadError::*;
        let kind = |native: DownloadError, fallback: DownloadError| {
            Worker::failure("Demo", "demo", native.combine(fallback)).kind
        };
        for native in [NoAudioFormat, Unplayable] {
            for fallback in [
                Timeout,
                RateLimited,
                BotCheck,
                Http(503),
                Transport,
                YtDlpFailed,
            ] {
                assert_eq!(
                    kind(native, fallback),
                    FailureKind::Retry,
                    "{native:?}+{fallback:?}"
                );
            }
            assert_eq!(kind(native, NoAudioFormat), FailureKind::Review);
            assert_eq!(kind(native, Unplayable), FailureKind::Review);
            assert_eq!(kind(native, YtDlpMissing), FailureKind::Review);
        }
        for definitive in [Unavailable, AgeRestricted, Live, TooLarge] {
            for other in [Timeout, RateLimited, NoAudioFormat] {
                assert_eq!(kind(definitive, other), FailureKind::Review);
                assert_eq!(kind(other, definitive), FailureKind::Review);
            }
        }
    }

    #[test]
    fn a_message_names_the_plugin_and_how_to_sign_in_to_it() {
        let failure = Worker::failure("Demo", "demo", DownloadError::AgeRestricted);
        assert_eq!(failure.message, "Demo only gives this song to signed-in adults. Try another version, or ask an administrator to sign in with `mint plugins login demo`.");
        assert_eq!(Worker::failure("Demo", "demo", DownloadError::Timeout).message, "Demo could not be reached.");
        let live = Worker::failure("Demo", "demo", DownloadError::Live);
        assert!(!live.message.contains("Demo") && live.kind == FailureKind::Review);
    }

    #[test]
    fn a_message_never_promises_a_retry() {
        use DownloadError::*;
        for error in [BotCheck, RateLimited, Forbidden, Http(503), Transport, Timeout, InvalidResponse, LengthMismatch, Io, YtDlpFailed] {
            let failure = Worker::failure("Demo", "demo", error);
            assert_eq!(failure.kind, FailureKind::Retry, "{error:?}");
            assert!(!failure.message.contains("retried"), "{error:?}");
        }
    }

    #[test]
    fn generic_native_player_error_is_not_definitive() {
        use DownloadError::*;
        let kind = |error: DownloadError| Worker::failure("Demo", "demo", error).kind;
        // What a plugin makes of a refusal that names no cause.
        let generic = Unplayable;
        for fallback in [RateLimited, Timeout, BotCheck, YtDlpFailed] {
            assert_eq!(
                kind(generic.combine(fallback)),
                FailureKind::Retry,
                "{fallback:?}"
            );
        }
        // Corroborated by the helper program, or nothing else could be tried.
        assert_eq!(kind(generic.combine(Unavailable)), FailureKind::Review);
        assert_eq!(kind(generic.combine(YtDlpMissing)), FailureKind::Review);
        assert_eq!(kind(generic), FailureKind::Review);
        assert_eq!(kind(Unavailable.combine(RateLimited)), FailureKind::Review);
    }
}
