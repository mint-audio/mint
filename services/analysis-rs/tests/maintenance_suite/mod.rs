use mint_analysis_lease::{Coordinator, MaintenanceOutcome};
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use std::time::Duration;
use uuid::Uuid;

async fn add_track(pool: &PgPool) -> Uuid {
    sqlx::query_scalar(
        "insert into tracks (title,artist,stage,file_path)
         values ('Synthetic','Fixture','ready','fixture') returning id",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

pub async fn exercise(pool: &PgPool) {
    sqlx::raw_sql(
        "delete from analysis_backfills; delete from tracks; delete from analysis_workers",
    )
    .execute(pool)
    .await
    .unwrap();
    let coordinator = Coordinator::new(pool.clone(), false);
    let missing = add_track(pool).await;
    let stale = add_track(pool).await;
    let fresh = add_track(pool).await;
    let running = add_track(pool).await;
    let failed = add_track(pool).await;
    let lease = Uuid::new_v4();
    let measured = json!({"synthetic": "preserved"});
    sqlx::query(
        "insert into track_analysis (track_id,version,status,result,updated_at)
         values ($1,2,'complete',$2,now()-interval '8 days'),
                ($3,2,'complete',$2,now()-interval '1 day'),
                ($4,2,'failed',$2,now()-interval '8 days')",
    )
    .bind(stale)
    .bind(sqlx::types::Json(&measured))
    .bind(fresh)
    .bind(failed)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into track_analysis (track_id,version,status,lease_id,lease_expires_at,updated_at)
         values ($1,2,'running',$2,now()+interval '10 minutes',now()-interval '8 days')",
    )
    .bind(running)
    .bind(lease)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into analysis_workers (id,mode,seen_at)
         values ('stale-worker','local',now()-interval '8 days'),
                ('fresh-worker','remote',now()-interval '1 day')",
    )
    .execute(pool)
    .await
    .unwrap();

    for (enabled, paused) in [(false, false), (true, true)] {
        let mut controls = super::controls();
        controls["enabled"] = json!(enabled);
        controls["paused"] = json!(paused);
        super::set_controls(pool, &controls).await;
        assert_eq!(coordinator.periodic_maintenance().await.unwrap(), None);
    }
    let mut controls = super::controls();
    controls["executionMode"] = json!("remote-only");
    super::set_controls(pool, &controls).await;
    assert_eq!(
        coordinator.periodic_maintenance().await.unwrap(),
        Some(MaintenanceOutcome {
            enqueued: 1,
            pruned_workers: 1,
            refreshed: 1,
        })
    );
    let row = sqlx::query("select status,result from track_analysis where track_id=$1")
        .bind(stale)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("status"), "pending");
    assert_eq!(row.get::<Value, _>("result"), measured);
    for (id, status) in [
        (missing, "pending"),
        (fresh, "complete"),
        (running, "running"),
        (failed, "failed"),
    ] {
        let actual: String =
            sqlx::query_scalar("select status from track_analysis where track_id=$1")
                .bind(id)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(actual, status);
    }
    assert!(coordinator.active(lease).await.unwrap().is_some());
    let worker_ids: Vec<String> = sqlx::query_scalar("select id from analysis_workers order by id")
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(worker_ids, ["fresh-worker"]);
    assert_eq!(
        coordinator.periodic_maintenance().await.unwrap(),
        Some(MaintenanceOutcome::default())
    );

    sqlx::raw_sql("delete from tracks; delete from analysis_workers")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "with inserted as (
             insert into tracks (title,artist,stage,file_path)
             select 'Synthetic','Fixture','ready','fixture' from generate_series(1,502)
             returning id
         )
         insert into track_analysis (track_id,version,status,result,updated_at)
         select id,2,'complete','{\"synthetic\":true}'::jsonb,now()-interval '8 days' from inserted",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into analysis_workers (id,mode,seen_at)
         select 'stale-' || n,'local',now()-interval '8 days' from generate_series(1,502) n",
    )
    .execute(pool)
    .await
    .unwrap();
    let mut locked = pool.begin().await.unwrap();
    sqlx::query("select track_id from track_analysis order by track_id limit 1 for update")
        .fetch_one(&mut *locked)
        .await
        .unwrap();
    sqlx::query("select id from analysis_workers order by id limit 1 for update")
        .fetch_one(&mut *locked)
        .await
        .unwrap();
    let pass = |pruned_workers, refreshed| MaintenanceOutcome {
        enqueued: 0,
        pruned_workers,
        refreshed,
    };
    for expected in [pass(500, 500), pass(1, 1), pass(0, 0)] {
        let outcome =
            tokio::time::timeout(Duration::from_secs(5), coordinator.periodic_maintenance())
                .await
                .expect("maintenance must skip locked rows")
                .unwrap();
        assert_eq!(outcome, Some(expected));
    }
    locked.rollback().await.unwrap();
    assert_eq!(
        coordinator.periodic_maintenance().await.unwrap(),
        Some(pass(1, 1))
    );
    let preserved: i64 = sqlx::query_scalar(
        "select count(*) from track_analysis
         where status='pending' and result='{\"synthetic\":true}'::jsonb",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(preserved, 502);

    sqlx::query(
        "insert into analysis_workers (id,mode,seen_at)
         values ('rollback-worker','local',now()-interval '8 days')",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "update track_analysis set status='complete',updated_at=now()-interval '8 days'
         where track_id=(select track_id from track_analysis order by track_id limit 1)",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "create function test_maintenance_failure() returns trigger language plpgsql
         as $$ begin raise exception 'synthetic failure'; end $$",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "create trigger test_maintenance_failure before update on track_analysis
         for each row execute function test_maintenance_failure()",
    )
    .execute(pool)
    .await
    .unwrap();
    assert!(coordinator.periodic_maintenance().await.is_err());
    let retained: bool = sqlx::query_scalar(
        "select exists(select 1 from analysis_workers where id='rollback-worker')",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(retained);
    sqlx::query("drop trigger test_maintenance_failure on track_analysis")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("drop function test_maintenance_failure()")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        coordinator.periodic_maintenance().await.unwrap(),
        Some(pass(1, 1))
    );
}
