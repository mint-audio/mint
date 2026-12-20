use mint_analysis_lease::{
    BackfillMode, Caller, Coordinator, EnqueueOptions, FinishMeta, ValidatedAnalysis,
    ANALYSIS_VERSION,
};
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

async fn reset(pool: &PgPool) {
    sqlx::query("delete from analysis_backfills")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("delete from tracks")
        .execute(pool)
        .await
        .unwrap();
}
async fn bulk(pool: &PgPool, count: i32) -> Vec<Uuid> {
    sqlx::query_scalar("insert into tracks (id,title,artist,stage,file_path,created_at) select ('00000000-0000-0000-0000-' || lpad(to_hex(n),12,'0'))::uuid,'Synthetic','Fixture','ready','fixture',now()-interval '1 day' from generate_series(1000,999+$1::integer) n returning id")
        .bind(count).fetch_all(pool).await.unwrap()
}
async fn add(pool: &PgPool, stage: &str, path: Option<&str>, existing: Option<&str>) -> Uuid {
    sqlx::query_scalar("insert into tracks (title,artist,stage,file_path,existing_file_path,created_at) values ('Synthetic','Fixture',$1::stage,$2,$3,now()-interval '1 day') returning id")
        .bind(stage).bind(path).bind(existing).fetch_one(pool).await.unwrap()
}
async fn job(pool: &PgPool, id: Uuid, version: i32, status: &str, token: Option<Uuid>) {
    sqlx::query("insert into track_analysis (track_id,version,status,attempts,lease_id,lease_expires_at,error) values ($1,$2,$3,2,$4,case when $4::uuid is null then null else now()+interval '10 minutes' end,'synthetic error')")
        .bind(id).bind(version).bind(status).bind(token).execute(pool).await.unwrap();
}
async fn get_job(pool: &PgPool, id: Uuid) -> (i32, String, i32, Option<Uuid>, Option<Uuid>) {
    sqlx::query_as("select version,status,attempts,lease_id,requested_by from track_analysis where track_id=$1")
        .bind(id).fetch_one(pool).await.unwrap()
}

pub async fn exercise(pool: &PgPool) {
    reset(pool).await;
    let coordinator = Coordinator::new(pool.clone(), false);
    assert!(coordinator.advance_backfill().await.unwrap().is_none());
    let empty = coordinator
        .start_backfill(BackfillMode::Missing, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (empty.total, empty.status.as_str(), empty.upper_bound),
        (0, "queued", None)
    );
    assert_eq!(
        coordinator.advance_backfill().await.unwrap().unwrap(),
        empty
    );
    assert_eq!(
        coordinator
            .enqueue(EnqueueOptions::default())
            .await
            .unwrap(),
        0
    );
    assert!(coordinator.cancel(None).await.unwrap().is_empty());
    assert_eq!(
        coordinator
            .advance_backfill()
            .await
            .unwrap()
            .unwrap()
            .status,
        "queued"
    );

    let user: Uuid = sqlx::query_scalar("insert into users (email,name,password_hash) values ('synthetic-backfill@example.test','Synthetic','fixture') returning id")
        .fetch_one(pool).await.unwrap();
    let mut ids = bulk(pool, 1203).await;
    ids.sort();
    let running_token = Uuid::new_v4();
    job(pool, ids[0], 1, "running", Some(running_token)).await;
    job(pool, ids[1], 2, "pending", None).await;
    job(pool, ids[2], 2, "failed", None).await;
    job(pool, ids[3], 1, "complete", None).await;
    sqlx::query("update track_analysis set result=$2 where track_id=$1")
        .bind(ids[3])
        .bind(sqlx::types::Json(json!({"synthetic":"preserved"})))
        .execute(pool)
        .await
        .unwrap();
    let skipped_stage = add(pool, "queued", Some("fixture"), None).await;
    let skipped_path = add(pool, "ready", None, None).await;
    let mut admissions = Vec::new();
    for _ in 0..6 {
        let c = coordinator.clone();
        admissions.push(tokio::spawn(async move {
            c.start_backfill(BackfillMode::All, Some(user))
                .await
                .unwrap()
        }));
    }
    let mut started = Vec::new();
    for task in admissions {
        if let Some(run) = task.await.unwrap() {
            started.push(run);
        }
    }
    assert_eq!(started.len(), 1);
    let started = &started[0];
    assert_eq!(started.total, 1203);
    assert_eq!(started.upper_bound, ids.last().copied());
    assert_eq!(started.status, "queuing");
    assert_eq!(started.requested_by, Some(user));
    assert!(coordinator
        .start_backfill(BackfillMode::All, None)
        .await
        .unwrap()
        .is_none());
    let low = Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
    let high = Uuid::parse_str("00000000-0000-0000-0000-00000000ffff").unwrap();
    sqlx::query("insert into tracks (id,title,artist,stage,file_path,created_at) values ($1,'Synthetic','Fixture','ready','late',now()+interval '1 second'),($2,'Synthetic','Fixture','ready','above',now()-interval '1 day')")
        .bind(low).bind(high).execute(pool).await.unwrap();
    let c1 = coordinator.clone();
    let c2 = coordinator.clone();
    let a = tokio::spawn(async move { c1.advance_backfill().await.unwrap().unwrap() });
    let b = tokio::spawn(async move { c2.advance_backfill().await.unwrap().unwrap() });
    let mut scans = [a.await.unwrap().scanned, b.await.unwrap().scanned];
    scans.sort();
    assert_eq!(scans, [500, 1000]);
    let restarted = Coordinator::new(pool.clone(), false);
    let final_batch = restarted.advance_backfill().await.unwrap().unwrap();
    assert_eq!(
        (
            final_batch.scanned,
            final_batch.queued,
            final_batch.status.as_str()
        ),
        (1203, 1201, "queued")
    );
    assert_eq!(final_batch.cursor, ids.last().copied());
    assert_eq!(
        get_job(pool, ids[0]).await,
        (1, "running".into(), 2, Some(running_token), None)
    );
    assert_eq!(
        get_job(pool, ids[1]).await,
        (2, "pending".into(), 2, None, None)
    );
    for id in [ids[2], ids[3]] {
        assert_eq!(
            get_job(pool, id).await,
            (ANALYSIS_VERSION, "pending".into(), 0, None, Some(user))
        );
    }
    let retained: Value = sqlx::query_scalar("select result from track_analysis where track_id=$1")
        .bind(ids[3])
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(retained, json!({"synthetic":"preserved"}));
    let count: i64 =
        sqlx::query_scalar("select count(*) from track_analysis where track_id=any($1)")
            .bind(vec![low, high, skipped_stage, skipped_path])
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(count, 0);
    assert!(restarted.active(running_token).await.unwrap().is_some());

    // Target cancellation fences its token but does not stop the global scan.
    let run = restarted
        .start_backfill(BackfillMode::All, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run.status, "queuing");
    assert_eq!(restarted.cancel(Some(ids[0])).await.unwrap(), vec![ids[0]]);
    assert!(restarted.active(running_token).await.unwrap().is_none());
    assert!(restarted
        .finish(running_token, None, Some("late"), FinishMeta::default())
        .await
        .unwrap()
        .is_empty());
    let status: String =
        sqlx::query_scalar("select status from analysis_backfills where id='global'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(status, "queuing");
    let c1 = restarted.clone();
    let c2 = restarted.clone();
    let a = tokio::spawn(async move { c1.advance_backfill().await.unwrap() });
    let b = tokio::spawn(async move { c2.cancel(None).await.unwrap() });
    a.await.unwrap();
    b.await.unwrap();
    let state = restarted.advance_backfill().await.unwrap().unwrap();
    assert_eq!(state.status, "cancelled");
    let active: i64 = sqlx::query_scalar(
        "select count(*) from track_analysis where status in ('pending','running')",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(active, 0);

    reset(pool).await;
    let v0 = add(pool, "ready", Some("x"), None).await;
    let v1_complete = add(pool, "ready", Some("x"), None).await;
    let v1_pending = add(pool, "analyzing", None, Some("existing")).await;
    let v2_failed = add(pool, "ready", Some("x"), None).await;
    let v2_cancelled = add(pool, "ready", Some("x"), None).await;
    let v2_complete = add(pool, "ready", Some("x"), None).await;
    let v1_running = add(pool, "ready", Some("x"), None).await;
    let missing = add(pool, "ready", Some(""), Some("fallback")).await;
    let _invalid_stage = add(pool, "queued", Some("x"), None).await;
    let _invalid_path = add(pool, "ready", None, None).await;
    job(pool, v0, 0, "complete", None).await;
    job(pool, v1_complete, 1, "complete", None).await;
    job(pool, v1_pending, 1, "pending", None).await;
    job(pool, v2_failed, 2, "failed", None).await;
    job(pool, v2_cancelled, 2, "cancelled", None).await;
    job(pool, v2_complete, 2, "complete", None).await;
    let token = Uuid::new_v4();
    job(pool, v1_running, 1, "running", Some(token)).await;
    let opt = EnqueueOptions {
        requested_by: Some(user),
        ..Default::default()
    };
    assert_eq!(restarted.enqueue(opt).await.unwrap(), 2);
    assert_eq!(
        get_job(pool, v0).await,
        (ANALYSIS_VERSION, "pending".into(), 0, None, Some(user))
    );
    assert_eq!(
        get_job(pool, missing).await,
        (ANALYSIS_VERSION, "pending".into(), 0, None, Some(user))
    );
    assert_eq!(
        restarted
            .enqueue(EnqueueOptions {
                retry_failed: true,
                ..opt
            })
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        get_job(pool, v2_failed).await,
        (ANALYSIS_VERSION, "pending".into(), 0, None, Some(user))
    );
    assert_eq!(
        restarted
            .enqueue(EnqueueOptions {
                upgrade_v1: true,
                ..opt
            })
            .await
            .unwrap(),
        2
    );
    for id in [v1_complete, v1_pending] {
        assert_eq!(
            get_job(pool, id).await,
            (ANALYSIS_VERSION, "pending".into(), 0, None, Some(user))
        );
    }
    assert_eq!(
        restarted
            .enqueue(EnqueueOptions {
                refresh: true,
                ..opt
            })
            .await
            .unwrap(),
        2
    );
    for id in [v2_cancelled, v2_complete] {
        assert_eq!(
            get_job(pool, id).await,
            (ANALYSIS_VERSION, "pending".into(), 0, None, Some(user))
        );
    }
    assert_eq!(
        get_job(pool, v1_running).await,
        (1, "running".into(), 2, Some(token), None)
    );
    assert_eq!(
        restarted
            .enqueue(EnqueueOptions {
                track_id: Some(v1_running),
                refresh: true,
                upgrade_v1: true,
                ..opt
            })
            .await
            .unwrap(),
        0
    );
    assert_eq!(restarted.enqueue(opt).await.unwrap(), 0);
    assert!(restarted
        .cancel(Some(missing))
        .await
        .unwrap()
        .contains(&missing));
    assert_eq!(
        restarted
            .enqueue(EnqueueOptions {
                track_id: Some(missing),
                refresh: true,
                ..opt
            })
            .await
            .unwrap(),
        1
    );

    // Missing preserves existing v1 rows; upgrade-v1 only updates existing old rows.
    reset(pool).await;
    let old = add(pool, "ready", Some("x"), None).await;
    let no_job = add(pool, "ready", Some("x"), None).await;
    let failed = add(pool, "ready", Some("x"), None).await;
    let run = add(pool, "ready", Some("x"), None).await;
    job(pool, old, 1, "complete", None).await;
    job(pool, failed, 0, "failed", None).await;
    job(pool, run, 1, "running", Some(token)).await;
    restarted
        .start_backfill(BackfillMode::Missing, Some(user))
        .await
        .unwrap();
    let scan = restarted.advance_backfill().await.unwrap().unwrap();
    assert_eq!((scan.scanned, scan.queued), (4, 2));
    assert_eq!(get_job(pool, old).await.1, "complete");
    assert_eq!(get_job(pool, failed).await.1, "pending");
    assert_eq!(get_job(pool, no_job).await.1, "pending");
    restarted
        .start_backfill(BackfillMode::UpgradeV1, Some(user))
        .await
        .unwrap();
    let scan = restarted.advance_backfill().await.unwrap().unwrap();
    assert_eq!((scan.scanned, scan.queued), (4, 1));
    assert_eq!(
        get_job(pool, old).await,
        (ANALYSIS_VERSION, "pending".into(), 0, None, Some(user))
    );
    assert_eq!(get_job(pool, run).await.3, Some(token));
    // New tracks are not inserted by upgrade-v1.
    let fresh = add(pool, "ready", Some("fresh"), None).await;
    restarted
        .start_backfill(BackfillMode::UpgradeV1, None)
        .await
        .unwrap();
    assert_eq!(
        restarted.advance_backfill().await.unwrap().unwrap().queued,
        0
    );
    let exists: bool =
        sqlx::query_scalar("select exists(select 1 from track_analysis where track_id=$1)")
            .bind(fresh)
            .fetch_one(pool)
            .await
            .unwrap();
    assert!(!exists);

    reset(pool).await;
    bulk(pool, 600).await;
    assert_eq!(
        restarted.enqueue(EnqueueOptions::default()).await.unwrap(),
        500
    );
    assert_eq!(
        restarted.enqueue(EnqueueOptions::default()).await.unwrap(),
        100
    );
    assert_eq!(
        restarted.enqueue(EnqueueOptions::default()).await.unwrap(),
        0
    );
    // Failure in a batch update rolls back the cursor and the queue together.
    reset(pool).await;
    let ids = bulk(pool, 501).await;
    restarted
        .start_backfill(BackfillMode::All, Some(user))
        .await
        .unwrap();
    sqlx::query("create function test_backfill_fail() returns trigger language plpgsql as $$ begin raise exception 'fixture failure'; end $$").execute(pool).await.unwrap();
    sqlx::query("create trigger test_backfill_fail before insert on track_analysis for each row execute function test_backfill_fail()").execute(pool).await.unwrap();
    assert!(restarted.advance_backfill().await.is_err());
    sqlx::query("drop trigger test_backfill_fail on track_analysis")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("drop function test_backfill_fail()")
        .execute(pool)
        .await
        .unwrap();
    let row = sqlx::query("select cursor,scanned,queued from analysis_backfills where id='global'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert!(row.get::<Option<Uuid>, _>("cursor").is_none());
    assert_eq!(row.get::<i32, _>("scanned"), 0);
    assert_eq!(row.get::<i32, _>("queued"), 0);
    let n: i64 = sqlx::query_scalar("select count(*) from track_analysis where track_id=any($1)")
        .bind(ids)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    assert_eq!(
        restarted.advance_backfill().await.unwrap().unwrap().scanned,
        500
    );

    // A validated result cannot finish an invalidated lease.
    let valid_corpus: Vec<Value> =
        serde_json::from_str(include_str!("../node-schema-corpus.json")).unwrap();
    let raw = serde_json::to_string(
        &valid_corpus
            .iter()
            .find(|c| c["name"] == "v2 baseline")
            .unwrap()["input"],
    )
    .unwrap();
    let result = ValidatedAnalysis::from_json_str(&raw).unwrap();
    let lease = restarted.claim(Caller::Local, None).await.unwrap().unwrap();
    assert_eq!(
        restarted.cancel(Some(lease.track_id)).await.unwrap(),
        vec![lease.track_id]
    );
    assert!(restarted
        .finish(lease.lease_id, Some(&result), None, FinishMeta::default())
        .await
        .unwrap()
        .is_empty());

    reset(pool).await;
    bulk(pool, 500).await;
    restarted
        .start_backfill(BackfillMode::All, None)
        .await
        .unwrap();
    let batch = restarted.advance_backfill().await.unwrap().unwrap();
    assert_eq!((batch.scanned, batch.status.as_str()), (500, "queuing"));
    let done = restarted.advance_backfill().await.unwrap().unwrap();
    assert_eq!((done.scanned, done.status.as_str()), (500, "queued"));

    // Node's Date conversion truncates the persisted snapshot to milliseconds.
    reset(pool).await;
    let within_millisecond = add(pool, "ready", Some("x"), None).await;
    sqlx::query("update tracks set created_at='2020-01-01 00:00:00.100500+00' where id=$1")
        .bind(within_millisecond)
        .execute(pool)
        .await
        .unwrap();
    restarted
        .start_backfill(BackfillMode::All, None)
        .await
        .unwrap();
    sqlx::query("update analysis_backfills set started_at='2020-01-01 00:00:00.100999+00' where id='global'")
        .execute(pool).await.unwrap();
    let scan = restarted.advance_backfill().await.unwrap().unwrap();
    assert_eq!((scan.total, scan.scanned, scan.queued), (1, 0, 0));
    assert_eq!(scan.started_at.timestamp_subsec_micros(), 100_000);
    assert_eq!(scan.updated_at.timestamp_subsec_micros() % 1_000, 0);

    reset(pool).await;
    bulk(pool, 3).await;
    let foreign_user = Uuid::new_v4();
    assert!(restarted
        .start_backfill(BackfillMode::All, Some(foreign_user))
        .await
        .is_err());
    assert!(restarted.advance_backfill().await.unwrap().is_none());
    assert!(restarted
        .enqueue(EnqueueOptions {
            requested_by: Some(foreign_user),
            ..Default::default()
        })
        .await
        .is_err());
    let jobs: i64 = sqlx::query_scalar("select count(*) from track_analysis")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(jobs, 0);
}
