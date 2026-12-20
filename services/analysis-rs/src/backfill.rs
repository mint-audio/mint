use crate::{Coordinator, ANALYSIS_VERSION};
use chrono::{DateTime, Timelike, Utc};
use sqlx::{postgres::PgRow, Row};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackfillMode {
    Missing,
    UpgradeV1,
    All,
}

impl BackfillMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::UpgradeV1 => "upgrade-v1",
            Self::All => "all",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backfill {
    pub id: String,
    pub mode: String,
    pub status: String,
    pub cursor: Option<Uuid>,
    pub upper_bound: Option<Uuid>,
    pub total: i32,
    pub scanned: i32,
    pub queued: i32,
    pub requested_by: Option<Uuid>,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Backfill {
    fn from_row(row: PgRow) -> Result<Self, sqlx::Error> {
        let milliseconds = |value: DateTime<Utc>| {
            value
                .with_nanosecond(value.nanosecond() / 1_000_000 * 1_000_000)
                .expect("valid millisecond")
        };
        Ok(Self {
            id: row.try_get("id")?,
            mode: row.try_get("mode")?,
            status: row.try_get("status")?,
            cursor: row.try_get("cursor")?,
            upper_bound: row.try_get("upper_bound")?,
            total: row.try_get("total")?,
            scanned: row.try_get("scanned")?,
            queued: row.try_get("queued")?,
            requested_by: row.try_get("requested_by")?,
            started_at: milliseconds(row.try_get("started_at")?),
            updated_at: milliseconds(row.try_get("updated_at")?),
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct EnqueueOptions {
    pub track_id: Option<Uuid>,
    pub requested_by: Option<Uuid>,
    pub retry_failed: bool,
    pub refresh: bool,
    pub upgrade_v1: bool,
}

impl Coordinator {
    /// Starts a single global snapshot, or returns None when a scan is already queuing.
    pub async fn start_backfill(
        &self,
        mode: BackfillMode,
        requested_by: Option<Uuid>,
    ) -> Result<Option<Backfill>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("select pg_advisory_xact_lock(35051002)")
            .execute(&mut *tx)
            .await?;
        let active: bool = sqlx::query_scalar(
            "select exists(select 1 from analysis_backfills where id='global' and status='queuing')"
        ).fetch_one(&mut *tx).await?;
        if active {
            tx.commit().await?;
            return Ok(None);
        }
        let row = sqlx::query(
            "insert into analysis_backfills (id,mode,status,cursor,upper_bound,total,scanned,queued,requested_by,started_at,updated_at)
             select 'global',$1,case when count(*)=0 then 'queued' else 'queuing' end,null,max(id::text)::uuid,count(*)::integer,0,0,$2,date_trunc('milliseconds',now()),clock_timestamp()
             from tracks where stage in ('ready','analyzing') and coalesce(file_path,existing_file_path) is not null and created_at <= now()
             on conflict (id) do update set mode=excluded.mode,status=excluded.status,cursor=excluded.cursor,upper_bound=excluded.upper_bound,total=excluded.total,scanned=excluded.scanned,queued=excluded.queued,requested_by=excluded.requested_by,started_at=excluded.started_at,updated_at=excluded.updated_at
             returning *",
        ).bind(mode.as_str()).bind(requested_by).fetch_one(&mut *tx).await?;
        let result = Backfill::from_row(row)?;
        tx.commit().await?;
        Ok(Some(result))
    }

    /// Advances one durable, atomic batch of at most 500 eligible snapshot tracks.
    pub async fn advance_backfill(&self) -> Result<Option<Backfill>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("select pg_advisory_xact_lock(35051002)")
            .execute(&mut *tx)
            .await?;
        let row = sqlx::query("select * from analysis_backfills where id='global'")
            .fetch_optional(&mut *tx)
            .await?;
        let Some(row) = row else {
            tx.commit().await?;
            return Ok(None);
        };
        let run = Backfill::from_row(row)?;
        if run.status != "queuing" {
            tx.commit().await?;
            return Ok(Some(run));
        }
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "select id from tracks where id <= $1 and created_at <= date_trunc('milliseconds',$2::timestamptz)
             and ($3::uuid is null or id > $3)
             and stage in ('ready','analyzing') and coalesce(file_path,existing_file_path) is not null
             order by id limit 500"
        ).bind(run.upper_bound).bind(run.started_at).bind(run.cursor)
            .fetch_all(&mut *tx).await?;
        let queued = if ids.is_empty() {
            0
        } else if run.mode == "upgrade-v1" {
            sqlx::query(
                "update track_analysis set version=$1,status='pending',error=null,attempts=0,lease_id=null,lease_expires_at=null,updated_at=now(),requested_by=$2
                 where track_id=any($3) and status <> 'running' and version < 2"
            ).bind(ANALYSIS_VERSION).bind(run.requested_by).bind(&ids)
                .execute(&mut *tx).await?.rows_affected()
        } else {
            sqlx::query(
                "insert into track_analysis (track_id,version,status,requested_by,updated_at)
                 select id,$1,'pending',$2,now() from tracks where id=any($3)
                 on conflict (track_id) do update set version=excluded.version,status='pending',error=null,attempts=0,lease_id=null,lease_expires_at=null,updated_at=now(),requested_by=excluded.requested_by
                 where track_analysis.status <> 'running'
                   and (track_analysis.status <> 'pending' or track_analysis.version not between 2 and $1)
                   and ($4 or track_analysis.version < 1)"
            ).bind(ANALYSIS_VERSION).bind(run.requested_by).bind(&ids).bind(run.mode == "all")
                .execute(&mut *tx).await?.rows_affected()
        };
        let row = sqlx::query(
            "update analysis_backfills set cursor=$1,status=$2,scanned=scanned+$3,queued=queued+$4,updated_at=clock_timestamp()
             where id='global' returning *"
        ).bind(ids.last().copied().or(run.cursor))
            .bind(if ids.len() < 500 { "queued" } else { "queuing" })
            .bind(ids.len() as i32).bind(queued as i32).fetch_one(&mut *tx).await?;
        let updated = Backfill::from_row(row)?;
        tx.commit().await?;
        Ok(Some(updated))
    }

    /// Enqueues at most 500 eligible tracks; running jobs are never overwritten.
    pub async fn enqueue(&self, options: EnqueueOptions) -> Result<u64, sqlx::Error> {
        let result = sqlx::query(
            "insert into track_analysis (track_id,version,status,requested_by,updated_at)
             select t.id,$1,'pending',$2,now() from tracks t
             left join track_analysis a on a.track_id=t.id
             where t.stage in ('ready','analyzing') and (t.file_path is not null or t.existing_file_path is not null)
               and ($3::uuid is null or t.id=$3)
               and (a.track_id is null or a.version<1 or ($4 and a.version<2)
                 or ($5 and a.status='failed') or ($6 and (a.status in ('complete','cancelled') or a.version<$1)))
               and (a.status is null or a.status <> 'running')
             order by t.id limit 500
             on conflict (track_id) do update set version=excluded.version,status='pending',error=null,attempts=0,lease_id=null,lease_expires_at=null,updated_at=now(),requested_by=excluded.requested_by
             where track_analysis.status <> 'running'"
        ).bind(ANALYSIS_VERSION).bind(options.requested_by).bind(options.track_id)
            .bind(options.upgrade_v1).bind(options.retry_failed).bind(options.refresh)
            .execute(&self.pool).await?;
        Ok(result.rows_affected())
    }

    /// Cancels pending/running rows; global cancellation also stops a queuing scan.
    pub async fn cancel(&self, track_id: Option<Uuid>) -> Result<Vec<Uuid>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if track_id.is_none() {
            sqlx::query("select pg_advisory_xact_lock(35051002)")
                .execute(&mut *tx)
                .await?;
            sqlx::query("update analysis_backfills set status='cancelled',updated_at=clock_timestamp() where id='global' and status='queuing'")
                .execute(&mut *tx).await?;
        }
        let rows = sqlx::query_scalar(
            "update track_analysis set status='cancelled',lease_id=null,lease_expires_at=null,updated_at=clock_timestamp()
             where status in ('pending','running') and ($1::uuid is null or track_id=$1) returning track_id"
        ).bind(track_id).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        Ok(rows)
    }
}
