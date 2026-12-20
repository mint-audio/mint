use crate::{Coordinator, EnqueueOptions};

/// Changes committed by one periodic maintenance pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MaintenanceOutcome {
    pub enqueued: u64,
    pub pruned_workers: u64,
    pub refreshed: u64,
}

impl Coordinator {
    /// Performs one bounded periodic pass while analysis is enabled and unpaused.
    ///
    /// The caller controls the cadence and must separately advance backfills even
    /// while analysis is paused. Existing measured results remain available
    /// while stale jobs await reanalysis.
    pub async fn periodic_maintenance(&self) -> Result<Option<MaintenanceOutcome>, sqlx::Error> {
        let controls = self.controls().await?;
        if !controls.enabled || controls.paused {
            return Ok(None);
        }

        let enqueued = self.enqueue(EnqueueOptions::default()).await?;
        let mut tx = self.pool.begin().await?;
        let pruned_workers = sqlx::query(
            "with stale as (
                 select id from analysis_workers
                 where seen_at < now() - interval '7 days'
                 order by seen_at,id limit 500 for update skip locked
             )
             delete from analysis_workers w using stale where w.id=stale.id",
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        let refreshed = sqlx::query(
            "with stale as (
                 select track_id from track_analysis
                 where status='complete' and updated_at < now() - interval '7 days'
                 order by updated_at,track_id limit 500 for update skip locked
             )
             update track_analysis a set status='pending',updated_at=now()
             from stale where a.track_id=stale.track_id",
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;

        Ok(Some(MaintenanceOutcome {
            enqueued,
            pruned_workers,
            refreshed,
        }))
    }
}
