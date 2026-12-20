//! Durable analysis coordination and measured-audio building blocks.
pub mod assembly;
mod backfill;
pub mod decoder;
pub mod dsp;
pub mod engine;
mod maintenance;
mod result;
pub mod v3;

pub use backfill::{Backfill, BackfillMode, EnqueueOptions};
use chrono::{Timelike, Utc};
pub use maintenance::MaintenanceOutcome;
pub use result::{ValidatedAnalysis, ValidationError, MAX_JSON_DEPTH};
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub const ANALYSIS_VERSION: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionMode {
    RemoteOnly,
    PreferRemote,
    Hybrid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Controls {
    pub enabled: bool,
    pub paused: bool,
    pub execution_mode: ExecutionMode,
    pub concurrency: i32,
    pub max_duration_sec: i32,
    pub timeout_sec: i32,
    pub interval_sec: i32,
    pub start_hour_utc: i32,
    pub end_hour_utc: i32,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            enabled: true,
            paused: false,
            execution_mode: ExecutionMode::Hybrid,
            concurrency: 1,
            max_duration_sec: 3600,
            timeout_sec: 300,
            interval_sec: 30,
            start_hour_utc: 0,
            end_hour_utc: 24,
        }
    }
}

impl Controls {
    /// Node falls back to the entire default object if any field is invalid.
    /// Only a missing executionMode is defaulted within an otherwise valid object.
    pub fn from_json(value: Option<&Value>, force_remote_only: bool) -> Self {
        fn parse(value: &Value, remote: bool) -> Option<Controls> {
            let obj = value.as_object()?;
            let number = |name: &str, min: i32, max: i32| {
                let n = obj.get(name)?.as_f64()?;
                if n.fract() == 0.0 && n >= f64::from(min) && n <= f64::from(max) {
                    Some(n as i32)
                } else {
                    None
                }
            };
            let mode = match obj.get("executionMode") {
                None => {
                    if remote {
                        ExecutionMode::RemoteOnly
                    } else {
                        ExecutionMode::Hybrid
                    }
                }
                Some(Value::String(s)) if s == "remote-only" => ExecutionMode::RemoteOnly,
                Some(Value::String(s)) if s == "prefer-remote" => ExecutionMode::PreferRemote,
                Some(Value::String(s)) if s == "hybrid" => ExecutionMode::Hybrid,
                _ => return None,
            };
            Some(Controls {
                enabled: obj.get("enabled")?.as_bool()?,
                paused: obj.get("paused")?.as_bool()?,
                execution_mode: mode,
                concurrency: number("concurrency", 1, 4)?,
                max_duration_sec: number("maxDurationSec", 10, 7200)?,
                timeout_sec: number("timeoutSec", 10, 900)?,
                interval_sec: number("intervalSec", 5, 3600)?,
                start_hour_utc: number("startHourUtc", 0, 23)?,
                end_hour_utc: number("endHourUtc", 0, 24)?,
            })
        }
        let mut controls = value
            .and_then(|v| parse(v, force_remote_only))
            .unwrap_or_default();
        if force_remote_only {
            controls.execution_mode = ExecutionMode::RemoteOnly;
        }
        controls
    }

    pub fn within_window(&self, hour: u32) -> bool {
        let hour = i64::from(hour);
        let start = i64::from(self.start_hour_utc);
        let end = i64::from(self.end_hour_utc);
        start == end
            || if start < end {
                hour >= start && hour < end
            } else {
                hour >= start || hour < end
            }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    Local,
    Remote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub track_id: Uuid,
    pub lease_id: Uuid,
    pub file_path: String,
    pub controls: Controls,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveLease {
    pub track_id: Uuid,
    pub file_path: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub enum WorkerMode {
    Local,
    Remote,
    Coordinator,
}

impl WorkerMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
            Self::Coordinator => "coordinator",
        }
    }
}

/// Outer None leaves an existing value unchanged; Some(None) clears it.
pub struct Telemetry {
    pub active_track_id: Option<Option<Uuid>>,
    pub engine_version: String,
    pub capabilities: Vec<String>,
    pub last_error: Option<Option<String>>,
}

#[derive(Default)]
pub struct FinishMeta<'a> {
    pub worker_id: Option<&'a str>,
    pub duration_ms: Option<f64>,
    pub engine_version: Option<&'a str>,
}

#[derive(Debug)]
pub enum FinishError {
    MissingResult,
    Database(sqlx::Error),
}

impl std::fmt::Display for FinishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingResult => f.write_str("A completed analysis must contain measured data"),
            Self::Database(error) => write!(f, "analysis persistence failed: {error}"),
        }
    }
}
impl std::error::Error for FinishError {}
impl From<sqlx::Error> for FinishError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

/// The supplied override should reflect ANALYSIS_REMOTE_ONLY == "true" in the host process.
#[derive(Clone)]
pub struct Coordinator {
    pool: PgPool,
    force_remote_only: bool,
}
impl Coordinator {
    pub fn new(pool: PgPool, force_remote_only: bool) -> Self {
        Self {
            pool,
            force_remote_only,
        }
    }

    pub async fn controls(&self) -> Result<Controls, sqlx::Error> {
        let value: Option<Value> =
            sqlx::query_scalar("select controls from analysis_settings where id = 'global'")
                .fetch_optional(&self.pool)
                .await?;
        Ok(Controls::from_json(value.as_ref(), self.force_remote_only))
    }

    pub async fn heartbeat(
        &self,
        id: &str,
        mode: WorkerMode,
        error: Option<&str>,
        telemetry: Telemetry,
    ) -> Result<(), sqlx::Error> {
        let active_specified = telemetry.active_track_id.is_some();
        let last_specified =
            telemetry.last_error.is_some() || error.is_some_and(|value| !value.is_empty());
        let last_error = telemetry
            .last_error
            .unwrap_or_else(|| error.map(str::to_string));
        let insert_last_error = last_error.as_deref().or(error);
        sqlx::query("insert into analysis_workers (id,mode,error,active_track_id,engine_version,capabilities,last_error) values ($1,$2,$3,$4,$5,$6,$7) on conflict (id) do update set mode=excluded.mode,error=excluded.error,seen_at=now(),engine_version=excluded.engine_version,capabilities=excluded.capabilities,active_track_id=case when $8 then excluded.active_track_id else analysis_workers.active_track_id end,last_error=case when $9 then $10 else analysis_workers.last_error end")
            .bind(id).bind(mode.as_str()).bind(error).bind(telemetry.active_track_id.flatten())
            .bind(telemetry.engine_version).bind(sqlx::types::Json(telemetry.capabilities)).bind(insert_last_error)
            .bind(active_specified).bind(last_specified).bind(last_error.as_deref()).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn claim(
        &self,
        caller: Caller,
        worker_id: Option<&str>,
    ) -> Result<Option<Lease>, sqlx::Error> {
        let admissible = |controls: &Controls| {
            controls.enabled
                && !controls.paused
                && controls.within_window(Utc::now().hour())
                && (caller != Caller::Local || controls.execution_mode != ExecutionMode::RemoteOnly)
        };
        let controls = self.controls().await?;
        if !admissible(&controls) {
            return Ok(None);
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("select pg_advisory_xact_lock(35051001)")
            .execute(&mut *tx)
            .await?;
        let value = loop {
            sqlx::query("insert into analysis_settings (id,controls) values ('global',$1) on conflict (id) do nothing")
                .bind(sqlx::types::Json(Controls::default()))
                .execute(&mut *tx)
                .await?;
            let value: Option<Value> = sqlx::query_scalar(
                "select controls from analysis_settings where id = 'global' for share",
            )
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(value) = value {
                break value;
            }
            // A concurrent delete can remove the row between the insert and the lock.
        };
        let controls = Controls::from_json(Some(&value), self.force_remote_only);
        if !admissible(&controls) {
            tx.commit().await?;
            return Ok(None);
        }
        sqlx::query("update track_analysis set status = case when attempts >= 3 then 'failed' else 'pending' end, error = 'Worker lease expired; check worker connectivity and retry failed analysis', lease_id = null, lease_expires_at = null, updated_at = now() where status = 'running' and lease_expires_at < now()")
            .execute(&mut *tx).await?;
        if caller == Caller::Local && controls.execution_mode == ExecutionMode::PreferRemote {
            let online: bool = sqlx::query_scalar("select exists(select 1 from analysis_workers where mode = 'remote' and seen_at > now() - interval '60 seconds')")
                .fetch_one(&mut *tx).await?;
            if online {
                tx.commit().await?;
                return Ok(None);
            }
        }
        let active: i64 =
            sqlx::query_scalar("select count(*) from track_analysis where status = 'running'")
                .fetch_one(&mut *tx)
                .await?;
        if active >= i64::from(controls.concurrency) {
            tx.commit().await?;
            return Ok(None);
        }
        let next = sqlx::query("select a.track_id, coalesce(t.file_path,t.existing_file_path) as file_path from track_analysis a join tracks t on t.id=a.track_id where a.status='pending' and a.version between 2 and $1 and t.stage in ('ready','analyzing') and coalesce(t.file_path,t.existing_file_path) is not null order by a.updated_at,a.track_id for update of a skip locked limit 1")
            .bind(ANALYSIS_VERSION).fetch_optional(&mut *tx).await?;
        let Some(row) = next else {
            tx.commit().await?;
            return Ok(None);
        };
        let track_id: Uuid = row.try_get("track_id")?;
        let file_path: String = row.try_get("file_path")?;
        let lease_id = Uuid::new_v4();
        sqlx::query("update track_analysis set status='running', lease_id=$1, attempts=attempts+1, lease_expires_at=clock_timestamp() + make_interval(secs => $2), updated_at=clock_timestamp(), error=null where track_id=$3")
            .bind(lease_id).bind(f64::from(controls.timeout_sec + 120)).bind(track_id).execute(&mut *tx).await?;
        if let Some(worker_id) = worker_id.filter(|id| !id.is_empty()) {
            sqlx::query(
                "update analysis_workers set active_track_id=$1, seen_at=clock_timestamp() where id=$2",
            )
            .bind(track_id)
            .bind(worker_id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(Some(Lease {
            track_id,
            lease_id,
            file_path,
            controls,
        }))
    }

    pub async fn active(&self, lease_id: Uuid) -> Result<Option<ActiveLease>, sqlx::Error> {
        let row = sqlx::query("select a.track_id, coalesce(t.file_path,t.existing_file_path) as file_path from track_analysis a join tracks t on t.id=a.track_id where a.lease_id=$1 and a.status='running' and a.lease_expires_at > now() limit 1")
            .bind(lease_id).fetch_optional(&self.pool).await?;
        row.map(|r| {
            Ok(ActiveLease {
                track_id: r.try_get("track_id")?,
                file_path: r.try_get("file_path")?,
            })
        })
        .transpose()
    }

    /// Persists validated measurements only while the matching locked lease is live.
    /// The fenced track update commits before the separate worker telemetry update.
    pub async fn finish(
        &self,
        lease_id: Uuid,
        result: Option<&ValidatedAnalysis>,
        error: Option<&str>,
        meta: FinishMeta<'_>,
    ) -> Result<Vec<Uuid>, FinishError> {
        let failed = error.is_some_and(|e| !e.is_empty());
        if result.is_none() && !failed {
            return Err(FinishError::MissingResult);
        }
        let mut tx = self.pool.begin().await?;
        let locked: Vec<Uuid> = sqlx::query_scalar(
            "select track_id from track_analysis where lease_id=$1 and status='running' order by track_id for update",
        )
        .bind(lease_id)
        .fetch_all(&mut *tx)
        .await?;
        if locked.is_empty() {
            tx.commit().await?;
            return Ok(Vec::new());
        }
        let rows: Vec<Uuid> = sqlx::query_scalar(
            "update track_analysis set status=$1, result=case when $2::jsonb is null then result else $2 end, version=coalesce($3,version), error=$4, lease_id=null, lease_expires_at=null, updated_at=clock_timestamp() where lease_id=$5 and status='running' and track_id=any($6) and lease_expires_at > clock_timestamp() returning track_id",
        )
        .bind(if failed { "failed" } else { "complete" })
        .bind(result.map(|v| sqlx::types::Json(v.as_json())))
        .bind(result.map(ValidatedAnalysis::version))
        .bind(error)
        .bind(lease_id)
        .bind(&locked)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        if !rows.is_empty() {
            if let Some(worker_id) = meta.worker_id.filter(|id| !id.is_empty()) {
                if failed {
                    sqlx::query("update analysis_workers set failed_count=failed_count+1, active_track_id=null, last_error=$1, seen_at=clock_timestamp() where id=$2")
                        .bind(error).bind(worker_id).execute(&self.pool).await?;
                } else {
                    let duration = meta
                        .duration_ms
                        .filter(|n| n.is_finite() && *n >= 0.0)
                        .map(|n| n.round().to_string());
                    let engine = meta.engine_version.filter(|v| !v.is_empty());
                    sqlx::query("update analysis_workers set completed_count=completed_count+1, avg_duration_ms=case when $1::text is null then avg_duration_ms when avg_duration_ms is null then $1::integer else round(((avg_duration_ms * completed_count) + $1::integer)::numeric / (completed_count + 1))::integer end, active_track_id=null, error=null, engine_version=coalesce($2,engine_version), seen_at=clock_timestamp() where id=$3")
                        .bind(duration).bind(engine).bind(worker_id).execute(&self.pool).await?;
                }
            }
        }
        Ok(rows)
    }

    /// Mirrors Node release: the matching running token can be released even if expired,
    /// until recovery or cancellation removes that token.
    pub async fn release(
        &self,
        lease_id: Uuid,
        worker_id: Option<&str>,
    ) -> Result<Vec<Uuid>, sqlx::Error> {
        if let Some(worker_id) = worker_id.filter(|id| !id.is_empty()) {
            sqlx::query(
                "update analysis_workers set active_track_id=null, seen_at=now() where id=$1",
            )
            .bind(worker_id)
            .execute(&self.pool)
            .await?;
        }
        sqlx::query_scalar("update track_analysis set status='pending', lease_id=null, lease_expires_at=null, updated_at=now() where lease_id=$1 and status='running' returning track_id")
            .bind(lease_id).fetch_all(&self.pool).await
    }
}
