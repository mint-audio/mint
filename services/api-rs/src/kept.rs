//! What the API keeps of other services: pictures and lyrics.
//!
//! `MINT_CACHE_DIR` is where, an absolute path. Without it things are kept in memory until a restart.
use super::*;
use mint_cache::{stats, Cache, Kind, Limits};
use std::{path::PathBuf, sync::OnceLock};

pub(super) static PICTURES: Kind = Kind::hours("Pictures", 30 * 24, 365, 2);
pub(super) static LYRICS: Kind = Kind::hours("Lyrics", 30 * 24, 365, 2);
/// Somebody may still write them down.
pub(super) static NO_LYRICS: Kind = Kind::hours("Lyrics", 24, 2, 0);

const LIMITS: Limits = Limits { entries: 4096, bytes: 64 << 20, entry_bytes: 4 << 20, disk_bytes: 3 << 30 };
const SAVE_EVERY: Duration = Duration::from_secs(60);
/// The days that the Health page adds up.
pub(super) const DAYS: i32 = 7;

pub(super) fn kept() -> &'static Cache {
    static KEPT: OnceLock<Cache> = OnceLock::new();
    KEPT.get_or_init(|| {
        let cache = Cache::new(LIMITS);
        let Some(dir) = std::env::var_os("MINT_CACHE_DIR").map(PathBuf::from).filter(|dir| dir.is_absolute()) else {
            return cache;
        };
        match cache.clone().with_disk(dir) {
            Ok(cache) => cache,
            Err(reason) => {
                eprintln!("Pictures and lyrics are kept in memory only: {reason}");
                cache
            }
        }
    })
}

/// Writes down, every minute, what people use and how often it was already here.
pub(super) fn spawn(state: State) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(SAVE_EVERY).await;
            let counted = stats::take();
            if save(&state.db, &counted).await.is_err() {
                stats::put_back(counted);
            }
            if let Ok(Err(reason)) = tokio::task::spawn_blocking(|| kept().save_popular()).await {
                eprintln!("The list of popular pictures was not saved: {reason}");
            }
        }
    });
}

type Counted = std::collections::BTreeMap<&'static str, stats::Counts>;

async fn save(db: &PgPool, counted: &Counted) -> Result<(), sqlx::Error> {
    if counted.is_empty() {
        return Ok(());
    }
    let column = |value: fn(&stats::Counts) -> i64| counted.values().map(value).collect::<Vec<_>>();
    sqlx::query(
        "INSERT INTO cache_days AS d(day,cache,hits,stale,misses,failed,refreshed) \
         SELECT current_date,* FROM unnest($1::text[],$2::bigint[],$3::bigint[],$4::bigint[],$5::bigint[],$6::bigint[]) \
         ON CONFLICT(day,cache) DO UPDATE SET hits=d.hits+excluded.hits,stale=d.stale+excluded.stale, \
           misses=d.misses+excluded.misses,failed=d.failed+excluded.failed,refreshed=d.refreshed+excluded.refreshed",
    )
    .bind(counted.keys().map(|name| name.to_string()).collect::<Vec<_>>())
    .bind(column(|c| c.hits))
    .bind(column(|c| c.stale))
    .bind(column(|c| c.misses))
    .bind(column(|c| c.failed))
    .bind(column(|c| c.refreshed))
    .execute(db)
    .await?;
    Ok(())
}

/// For the Health page: each sort of answer, the most asked first.
pub(super) async fn overview(db: &mut sqlx::PgConnection) -> Result<serde_json::Value, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT json_build_object('days',$1::int,'kinds',coalesce(json_agg(json_build_object('name',cache,'hits',hits,'misses',misses, \
           'failed',failed,'refreshed',refreshed) ORDER BY hits+misses+failed DESC,cache),'[]')) \
         FROM (SELECT cache,sum(hits+stale)::bigint AS hits,sum(misses)::bigint AS misses,sum(failed)::bigint AS failed, \
           sum(refreshed)::bigint AS refreshed FROM cache_days WHERE day>current_date-$1 GROUP BY cache) totals",
    )
    .bind(DAYS)
    .fetch_one(db)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis_read::tests::isolated_database;

    #[tokio::test]
    async fn counts_add_up_over_the_days_the_page_shows() -> anyhow::Result<()> {
        let (_scratch, _postgres, pool) = isolated_database().await?;
        let mut conn = pool.acquire().await?;
        assert_eq!(overview(&mut conn).await?, serde_json::json!({"days": DAYS, "kinds": []}));
        let counts = |hits| stats::Counts { hits, stale: 1, misses: 2, failed: 1, refreshed: 3 };
        save(&pool, &Counted::new()).await?;
        save(&pool, &Counted::from([("Albums", counts(1)), ("Pictures", counts(90))])).await?;
        save(&pool, &Counted::from([("Pictures", counts(5))])).await?;
        sqlx::query("INSERT INTO cache_days(day,cache,hits) VALUES(current_date-7,'Pictures',1000),(current_date-6,'Albums',2)")
            .execute(&pool)
            .await?;
        assert_eq!(
            overview(&mut conn).await?["kinds"],
            serde_json::json!([
                {"name": "Pictures", "hits": 97, "misses": 4, "failed": 2, "refreshed": 6},
                {"name": "Albums", "hits": 4, "misses": 2, "failed": 1, "refreshed": 3},
            ])
        );
        Ok(())
    }
}
