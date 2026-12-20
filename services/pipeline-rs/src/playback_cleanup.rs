//! Bounded, opt-in cleanup of expired playback queues.

use anyhow::{anyhow, Result};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::time::Duration;
use tokio::{sync::watch, time::timeout};

const INTERVAL: Duration = Duration::from_secs(60 * 60);
const OPERATION_TIMEOUT: Duration = Duration::from_secs(45);

/// A completed delete or a stop observed before any delete started.
#[derive(Debug, PartialEq, Eq)]
pub enum CleanupOutcome {
    Complete(u64),
    Cancelled,
}

/// Delete at most ten expired queues. Once started, the transaction is drained
/// even if stop is requested. Do not drop this future while it is running.
pub async fn cleanup_once(pool: &PgPool, stop: &watch::Receiver<bool>) -> Result<CleanupOutcome> {
    if *stop.borrow() {
        return Ok(CleanupOutcome::Cancelled);
    }
    let result = timeout(OPERATION_TIMEOUT, async {
        let mut tx = pool.begin().await?;
        sqlx::query("set local lock_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("set local statement_timeout = '30s'")
            .execute(&mut *tx)
            .await?;
        let deleted = sqlx::query(
            "with expired as (
                select id from playback_queues where expires_at <= now()
                order by expires_at, id limit 10 for update skip locked
             )
             delete from playback_queues q using expired
             where q.id = expired.id and q.expires_at <= now()",
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok::<_, sqlx::Error>(deleted)
    })
    .await;
    match result {
        Ok(Ok(count)) => Ok(CleanupOutcome::Complete(count)),
        Ok(Err(_)) => Err(anyhow!(
            "Playback queue cleanup failed; outcome may be unknown"
        )),
        Err(_) => Err(anyhow!(
            "Playback queue cleanup timed out; outcome may be unknown"
        )),
    }
}

/// Run immediately and then one hour after each completion, until `stop` is
/// true. Sender closure alone does not stop the scheduler. Errors are sanitized.
/// The caller must await this future after requesting shutdown, not abort it.
pub async fn run_scheduler(database_url: &str, stop: watch::Receiver<bool>) -> Result<()> {
    if *stop.borrow() {
        return Ok(());
    }
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(10))
        .connect_lazy(database_url)
        .map_err(|_| anyhow!("Invalid playback cleanup database configuration"))?;
    schedule(&pool, stop, INTERVAL).await
}

async fn schedule(
    pool: &PgPool,
    mut stop: watch::Receiver<bool>,
    interval: Duration,
) -> Result<()> {
    loop {
        match cleanup_once(pool, &stop).await? {
            CleanupOutcome::Cancelled => return Ok(()),
            CleanupOutcome::Complete(_) => {}
        }

        if *stop.borrow() {
            return Ok(());
        }
        tokio::select! {
            biased;
            _ = crate::stopped(&mut stop) => return Ok(()),
            _ = tokio::time::sleep(interval) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::postgres::PgConnectOptions;
    use std::{str::FromStr, time::SystemTime};
    use url::Url;

    fn fixture_url(input: &str) -> Result<Url> {
        let (_, rest) = input
            .split_once("://")
            .ok_or_else(|| anyhow!("invalid fixture URL"))?;
        let (authority, path) = rest
            .split_once('/')
            .ok_or_else(|| anyhow!("invalid fixture URL"))?;
        let host = authority.rsplit('@').next().unwrap_or("");
        let valid_host = host == "127.0.0.1"
            || host.strip_prefix("127.0.0.1:").is_some_and(|port| {
                !port.is_empty()
                    && port.bytes().all(|byte| byte.is_ascii_digit())
                    && port.parse::<u16>().is_ok_and(|port| port != 0)
            });
        if !valid_host || path != "mint_library_test" {
            return Err(anyhow!("invalid fixture URL"));
        }
        let mut url = Url::parse(input).map_err(|_| anyhow!("invalid fixture URL"))?;
        if !matches!(url.scheme(), "postgres" | "postgresql")
            || url.host_str() != Some("127.0.0.1")
            || url.path() != "/mint_library_test"
            || url.port() == Some(0)
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(anyhow!("invalid fixture URL"));
        }
        if url.password().is_none() {
            url.set_password(Some(""))
                .map_err(|_| anyhow!("invalid fixture URL"))?;
        }
        Ok(url)
    }

    #[test]
    fn rejects_non_fixture_urls() {
        for value in [
            "postgres://localhost/mint_library_test",
            "postgres://127.1/mint_library_test",
            "postgres://127.0.0.1/other/../mint_library_test",
            "postgres://127.0.0.1/postgres",
            "postgres://127.0.0.1/mint_library_test?host=other",
            "postgres://127.0.0.1/mint_library_test#fragment",
        ] {
            assert!(fixture_url(value).is_err());
        }
    }

    #[tokio::test]
    #[ignore = "requires disposable local PostgreSQL with CREATE DATABASE"]
    async fn disposable_postgres_cleanup_and_shutdown() -> Result<()> {
        let configured = std::env::var("PIPELINE_TEST_DATABASE_URL")
            .map_err(|_| anyhow!("missing fixture database URL"))?;
        let mut url = fixture_url(&configured)?;
        let options = PgConnectOptions::from_str(url.as_str())
            .map_err(|_| anyhow!("invalid fixture database URL"))?;
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone().database("postgres"))
            .await
            .map_err(|_| anyhow!("fixture database unavailable"))?;
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        let name = format!("mint_pq_{}_{}", std::process::id(), nonce);
        sqlx::query(&format!("create database \"{name}\" template template0"))
            .execute(&admin)
            .await?;
        url.set_path(&name);
        let result = async {
            let pool = PgPoolOptions::new()
                .max_connections(4)
                .connect_with(options.database(&name))
                .await?;
            let result = exercise(&pool, url.as_str()).await;
            pool.close().await;
            result
        }
        .await;
        let drop_result = sqlx::query(&format!("drop database \"{name}\" with (force)"))
            .execute(&admin)
            .await;
        admin.close().await;
        drop_result?;
        result
    }

    async fn exercise(pool: &PgPool, url: &str) -> Result<()> {
        sqlx::query("create table playback_queues (id integer primary key, expires_at timestamptz not null)")
                    .execute(pool).await?;
        sqlx::query("create table queue_entries (queue_id integer references playback_queues on delete cascade)")
                    .execute(pool).await?;
        sqlx::query("insert into playback_queues select n, case when n <= 23 then now() - interval '1 hour' else now() + interval '1 hour' end from generate_series(1, 25) n")
                    .execute(pool).await?;
        sqlx::query("insert into queue_entries select id from playback_queues")
            .execute(pool)
            .await?;
        let (sender, stop) = watch::channel(false);
        assert_eq!(
            cleanup_once(pool, &stop).await?,
            CleanupOutcome::Complete(10)
        );
        let first_ids: Vec<i32> = sqlx::query_scalar("select id from playback_queues order by id")
            .fetch_all(pool)
            .await?;
        assert_eq!(first_ids, (11..=25).collect::<Vec<_>>());
        assert_eq!(
            cleanup_once(pool, &stop).await?,
            CleanupOutcome::Complete(10)
        );
        assert_eq!(
            cleanup_once(pool, &stop).await?,
            CleanupOutcome::Complete(3)
        );
        assert_eq!(
            cleanup_once(pool, &stop).await?,
            CleanupOutcome::Complete(0)
        );
        let ids: Vec<i32> = sqlx::query_scalar("select id from playback_queues order by id")
            .fetch_all(pool)
            .await?;
        assert_eq!(ids, [24, 25]);
        let entries: i64 = sqlx::query_scalar("select count(*) from queue_entries")
            .fetch_one(pool)
            .await?;
        assert_eq!(entries, 2);

        sqlx::query("insert into playback_queues select n, now() - interval '1 hour' from generate_series(30, 50) n")
                    .execute(pool).await?;
        let (a, b) = tokio::join!(cleanup_once(pool, &stop), cleanup_once(pool, &stop));
        assert_eq!(a?.into_count() + b?.into_count(), 20);
        assert_eq!(
            cleanup_once(pool, &stop).await?,
            CleanupOutcome::Complete(1)
        );

        sqlx::query("insert into playback_queues values (55, now() - interval '1 hour')")
            .execute(pool)
            .await?;
        let mut extension = pool.begin().await?;
        sqlx::query(
            "update playback_queues set expires_at = now() + interval '1 hour' where id = 55",
        )
        .execute(&mut *extension)
        .await?;
        assert_eq!(
            cleanup_once(pool, &stop).await?,
            CleanupOutcome::Complete(0)
        );
        extension.commit().await?;
        assert_eq!(
            cleanup_once(pool, &stop).await?,
            CleanupOutcome::Complete(0)
        );

        sqlx::query("insert into playback_queues select n, now() - interval '1 hour' from generate_series(60, 80) n")
                    .execute(pool).await?;
        let (tx, rx) = watch::channel(false);
        let scheduled = tokio::spawn({
            let pool = pool.clone();
            async move { schedule(&pool, rx, Duration::from_millis(50)).await }
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let remaining: i64 = sqlx::query_scalar(
                    "select count(*) from playback_queues where id between 60 and 80",
                )
                .fetch_one(pool)
                .await
                .unwrap();
                if remaining == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        tx.send(true)?;
        scheduled.await??;

        sqlx::query("insert into playback_queues values (90, now() - interval '1 hour')")
            .execute(pool)
            .await?;
        let mut lock = pool.begin().await?;
        sqlx::query("lock table playback_queues in access exclusive mode")
            .execute(&mut *lock)
            .await?;
        let (tx, rx) = watch::channel(false);
        let scheduler_url = url.to_owned();
        let scheduled = tokio::spawn(async move { run_scheduler(&scheduler_url, rx).await });
        tokio::time::timeout(Duration::from_secs(3), async {
                    loop {
                        let waiting: bool = sqlx::query_scalar("select exists(select 1 from pg_locks where relation = 'playback_queues'::regclass and not granted)")
                            .fetch_one(pool).await.unwrap();
                        if waiting { break; }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }).await?;
        tx.send(true)?;
        assert!(!scheduled.is_finished());
        lock.commit().await?;
        scheduled.await??;
        let exists: bool =
            sqlx::query_scalar("select exists(select 1 from playback_queues where id = 90)")
                .fetch_one(pool)
                .await?;
        assert!(!exists);
        sender.send(true)?;
        assert_eq!(cleanup_once(pool, &stop).await?, CleanupOutcome::Cancelled);
        let mut lock = pool.begin().await?;
        sqlx::query("lock table playback_queues in access exclusive mode")
            .execute(&mut *lock)
            .await?;
        let (tx, rx) = watch::channel(false);
        let scheduler_url = url.to_owned();
        let scheduled = tokio::spawn(async move { run_scheduler(&scheduler_url, rx).await });
        tokio::time::sleep(Duration::from_millis(200)).await;
        tx.send(true)?;
        let error = scheduled.await?.unwrap_err().to_string();
        assert!(error.contains("failed"));
        lock.rollback().await?;
        sqlx::query("drop table queue_entries")
            .execute(pool)
            .await?;
        sqlx::query("drop table playback_queues")
            .execute(pool)
            .await?;
        let (_tx, rx) = watch::channel(false);
        let error = cleanup_once(pool, &rx).await.unwrap_err().to_string();
        assert!(error.contains("failed"));
        assert!(!error.contains("playback_queues"));
        Ok(())
    }

    impl CleanupOutcome {
        fn into_count(self) -> u64 {
            match self {
                Self::Complete(count) => count,
                Self::Cancelled => panic!("unexpected cancellation"),
            }
        }
    }
}
