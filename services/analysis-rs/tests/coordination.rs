use chrono::{Timelike, Utc};
use mint_analysis_lease::{
    Caller, Controls, Coordinator, ExecutionMode, FinishError, FinishMeta, Telemetry,
    ValidatedAnalysis, WorkerMode,
};
use serde_json::{json, Value};
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    PgPool, Row,
};
use std::{str::FromStr, time::Duration};
use url::Url;
use uuid::Uuid;

mod backfill_suite;
mod maintenance_suite;

#[test]
fn json_values_cannot_represent_node_valid_lone_surrogates() {
    assert!(serde_json::from_str::<Value>(r#""\ud800""#).is_err());
}

fn admin_url_options(url: &str, allow_create: bool) -> Result<PgConnectOptions, &'static str> {
    if !allow_create {
        return Err("ANALYSIS_TEST_ALLOW_CREATE must be 1 for URL mode");
    }
    let parsed = Url::parse(url).map_err(|_| "invalid PostgreSQL admin URL")?;
    if !matches!(parsed.scheme(), "postgres" | "postgresql")
        || !matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]"))
        || parsed.port().is_none()
        || parsed.username().is_empty()
        || parsed.password().is_none()
        || parsed.path() != "/postgres"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("admin URL must use an explicit numeric loopback host, port, user, password and /postgres, without query or fragment");
    }
    PgConnectOptions::from_str(url).map_err(|_| "invalid PostgreSQL admin URL")
}

#[test]
fn admin_url_requires_safe_explicit_opt_in() {
    let valid = "postgres://fixture:fixture@127.0.0.1:5432/postgres";
    assert!(admin_url_options(valid, true).is_ok());
    assert!(admin_url_options("postgresql://fixture:fixture@[::1]:5432/postgres", true).is_ok());
    assert!(admin_url_options(valid, false).is_err());
    for invalid in [
        "http://fixture:fixture@127.0.0.1:5432/postgres",
        "postgres://fixture:fixture@localhost:5432/postgres",
        "postgres://fixture:fixture@192.0.2.1:5432/postgres",
        "postgres://fixture:fixture@127.0.0.1/postgres",
        "postgres://fixture@127.0.0.1:5432/postgres",
        "postgres://fixture:fixture@127.0.0.1:5432/fixture",
        "postgres://fixture:fixture@127.0.0.1:5432/postgres?host=192.0.2.1",
        "postgres://fixture:fixture@127.0.0.1:5432/postgres#fragment",
    ] {
        assert!(admin_url_options(invalid, true).is_err());
    }
}

fn controls() -> Value {
    json!({"enabled":true,"paused":false,"executionMode":"hybrid","concurrency":1,
        "maxDurationSec":3600,"timeoutSec":300,"intervalSec":30,"startHourUtc":0,"endHourUtc":24})
}

#[test]
fn controls_validation_and_windows() {
    let mut v = controls();
    v.as_object_mut().unwrap().remove("executionMode");
    assert_eq!(
        Controls::from_json(Some(&v), false).execution_mode,
        ExecutionMode::Hybrid
    );
    assert_eq!(
        Controls::from_json(Some(&v), true).execution_mode,
        ExecutionMode::RemoteOnly
    );
    for (field, invalid) in [
        ("concurrency", json!(0)),
        ("concurrency", json!(4.5)),
        ("maxDurationSec", json!(7201)),
        ("timeoutSec", json!(9)),
        ("intervalSec", json!(3601)),
        ("startHourUtc", json!(24)),
        ("endHourUtc", json!(25)),
        ("enabled", json!("true")),
        ("executionMode", Value::Null),
    ] {
        let mut bad = controls();
        bad[field] = invalid;
        assert_eq!(
            Controls::from_json(Some(&bad), false),
            Controls::default(),
            "{field}"
        );
    }
    let c = Controls::from_json(
        Some(
            &json!({"enabled":false,"paused":true,"concurrency":4,"maxDurationSec":10,"timeoutSec":900,"intervalSec":5,"startHourUtc":23,"endHourUtc":2}),
        ),
        false,
    );
    assert!(
        !c.enabled && c.paused && c.within_window(23) && c.within_window(1) && !c.within_window(2)
    );
    let c = Controls {
        start_hour_utc: 5,
        end_hour_utc: 5,
        ..c
    };
    assert!(c.within_window(0) && c.within_window(23));
    let c = Controls {
        start_hour_utc: 5,
        end_hour_utc: 7,
        ..c
    };
    assert!(!c.within_window(4) && c.within_window(5) && !c.within_window(7));
}

async fn insert_track(
    pool: &PgPool,
    stage: &str,
    path: Option<&str>,
    existing: Option<&str>,
    version: i32,
    status: &str,
    order: i32,
) -> Uuid {
    let id: Uuid = sqlx::query_scalar("insert into tracks (title,artist,stage,file_path,existing_file_path) values ('Synthetic','Fixture',$1::stage,$2,$3) returning id")
        .bind(stage).bind(path).bind(existing).fetch_one(pool).await.unwrap();
    sqlx::query("insert into track_analysis (track_id,version,status,updated_at) values ($1,$2,$3,now() + make_interval(secs => $4))")
        .bind(id).bind(version).bind(status).bind(f64::from(order)).execute(pool).await.unwrap();
    id
}
async fn set_controls(pool: &PgPool, value: &Value) {
    sqlx::query("insert into analysis_settings (id,controls) values ('global',$1) on conflict (id) do update set controls=excluded.controls")
        .bind(sqlx::types::Json(value)).execute(pool).await.unwrap();
}
fn telemetry() -> Telemetry {
    Telemetry {
        active_track_id: None,
        engine_version: "fixture".into(),
        capabilities: vec![],
        last_error: None,
    }
}

async fn exercise(pool: PgPool) {
    let worker = Coordinator::new(pool.clone(), false);
    let mut t = telemetry();
    t.last_error = Some(None);
    worker
        .heartbeat(
            "heartbeat-regression",
            WorkerMode::Local,
            Some("insert error"),
            t,
        )
        .await
        .unwrap();
    let last_error = || async {
        sqlx::query_scalar::<_, Option<String>>(
            "select last_error from analysis_workers where id='heartbeat-regression'",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    assert_eq!(last_error().await.as_deref(), Some("insert error"));
    let mut t = telemetry();
    t.last_error = Some(None);
    worker
        .heartbeat(
            "heartbeat-regression",
            WorkerMode::Local,
            Some("update error"),
            t,
        )
        .await
        .unwrap();
    assert_eq!(last_error().await, None);
    worker
        .heartbeat(
            "heartbeat-regression",
            WorkerMode::Local,
            Some("previous"),
            telemetry(),
        )
        .await
        .unwrap();
    worker
        .heartbeat(
            "heartbeat-regression",
            WorkerMode::Local,
            Some(""),
            telemetry(),
        )
        .await
        .unwrap();
    assert_eq!(last_error().await.as_deref(), Some("previous"));
    worker
        .heartbeat(
            "heartbeat-empty-insert",
            WorkerMode::Local,
            Some(""),
            telemetry(),
        )
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, Option<String>>(
            "select last_error from analysis_workers where id='heartbeat-empty-insert'"
        )
        .fetch_one(&pool)
        .await
        .unwrap()
        .as_deref(),
        Some("")
    );
    set_controls(&pool, &controls()).await;
    let _queued = insert_track(&pool, "queued", Some("queued"), None, 2, "pending", -100).await;
    let _old = insert_track(&pool, "ready", Some("old"), None, 1, "pending", -99).await;
    let _missing = insert_track(&pool, "ready", None, None, 2, "pending", -98).await;
    let first = insert_track(
        &pool,
        "ready",
        Some("primary"),
        Some("fallback"),
        2,
        "pending",
        -20,
    )
    .await;
    let second = insert_track(
        &pool,
        "analyzing",
        None,
        Some("existing"),
        2,
        "pending",
        -10,
    )
    .await;
    worker
        .heartbeat("w", WorkerMode::Local, None, telemetry())
        .await
        .unwrap();
    let mut joins = Vec::new();
    for _ in 0..12 {
        let c = worker.clone();
        joins.push(tokio::spawn(async move {
            c.claim(Caller::Local, Some("w")).await.unwrap()
        }));
    }
    let mut leases = Vec::new();
    for j in joins {
        if let Some(l) = j.await.unwrap() {
            leases.push(l);
        }
    }
    assert_eq!(leases.len(), 1);
    let lease = &leases[0];
    assert_eq!(lease.track_id, first);
    assert_eq!(lease.file_path, "primary");
    assert_eq!(
        worker
            .active(lease.lease_id)
            .await
            .unwrap()
            .unwrap()
            .file_path
            .as_deref(),
        Some("primary")
    );
    let row = sqlx::query("select attempts, lease_expires_at > now() + interval '419 seconds' as expires, active_track_id from track_analysis,analysis_workers where track_id=$1 and id='w'").bind(first).fetch_one(&pool).await.unwrap();
    assert_eq!(row.get::<i32, _>("attempts"), 1);
    assert!(row.get::<bool, _>("expires"));
    assert_eq!(row.get::<Uuid, _>("active_track_id"), first);
    worker
        .heartbeat("w", WorkerMode::Local, None, telemetry())
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, Option<Uuid>>(
            "select active_track_id from analysis_workers where id='w'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        Some(first)
    );
    assert!(worker
        .release(Uuid::new_v4(), None)
        .await
        .unwrap()
        .is_empty());
    assert!(worker.active(Uuid::new_v4()).await.unwrap().is_none());
    sqlx::query("update tracks set file_path=null where id=$1")
        .bind(first)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        worker
            .active(lease.lease_id)
            .await
            .unwrap()
            .unwrap()
            .file_path
            .as_deref(),
        Some("fallback")
    );
    sqlx::query(
        "update track_analysis set lease_expires_at=now()-interval '1 second' where track_id=$1",
    )
    .bind(first)
    .execute(&pool)
    .await
    .unwrap();
    assert!(worker.active(lease.lease_id).await.unwrap().is_none());
    // Recovery reprioritizes the expired row by updated_at, so the older pending row wins.
    let restarted = Coordinator::new(pool.clone(), false);
    let next = restarted.claim(Caller::Local, None).await.unwrap().unwrap();
    assert_eq!(next.track_id, second);
    assert_eq!(next.file_path, "existing");
    assert!(restarted
        .release(lease.lease_id, None)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        restarted.release(next.lease_id, Some("w")).await.unwrap(),
        vec![second]
    );
    assert!(restarted
        .release(next.lease_id, None)
        .await
        .unwrap()
        .is_empty());
    assert!(sqlx::query_scalar::<_, Option<Uuid>>(
        "select active_track_id from analysis_workers where id='w'"
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .is_none());
    // Cancelled leases cannot be revived by release, even across a restart.
    let c = restarted.claim(Caller::Local, None).await.unwrap().unwrap();
    sqlx::query("update track_analysis set status='cancelled',lease_id=null,lease_expires_at=null where track_id=$1").bind(c.track_id).execute(&pool).await.unwrap();
    assert!(restarted
        .release(c.lease_id, None)
        .await
        .unwrap()
        .is_empty());
    assert!(restarted.active(c.lease_id).await.unwrap().is_none());
    // The third expired attempt is failed; attempts below three are requeued.
    sqlx::query("update track_analysis set status='running', attempts=3,lease_id=$1,lease_expires_at=now()-interval '1 second' where track_id=$2").bind(Uuid::new_v4()).bind(first).execute(&pool).await.unwrap();
    let _ = restarted.claim(Caller::Remote, None).await.unwrap();
    let state: (String, i32, Option<String>) =
        sqlx::query_as("select status,attempts,error from track_analysis where track_id=$1")
            .bind(first)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state.0, "failed");
    assert_eq!(state.1, 3);
    assert!(state.2.unwrap().contains("lease expired"));
    sqlx::query("update track_analysis set status='pending', lease_id=null,lease_expires_at=null where track_id=$1").bind(second).execute(&pool).await.unwrap();
    for patch in [
        json!({"enabled":false}),
        json!({"paused":true}),
        json!({"executionMode":"remote-only"}),
    ] {
        let mut v = controls();
        v.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        set_controls(&pool, &v).await;
        assert!(restarted
            .claim(Caller::Local, None)
            .await
            .unwrap()
            .is_none());
    }
    let hour = Utc::now().hour();
    let mut closed = controls();
    closed["startHourUtc"] = json!((hour + 2) % 24);
    closed["endHourUtc"] = json!((hour + 3) % 24);
    set_controls(&pool, &closed).await;
    assert!(restarted
        .claim(Caller::Remote, None)
        .await
        .unwrap()
        .is_none());
    let mut v = controls();
    v["executionMode"] = json!("prefer-remote");
    set_controls(&pool, &v).await;
    restarted
        .heartbeat("remote", WorkerMode::Remote, None, telemetry())
        .await
        .unwrap();
    assert!(restarted
        .claim(Caller::Local, None)
        .await
        .unwrap()
        .is_none());
    let remote = restarted
        .claim(Caller::Remote, Some("remote"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remote.track_id, second);
    restarted
        .release(remote.lease_id, Some("remote"))
        .await
        .unwrap();
    sqlx::query(
        "update analysis_workers set seen_at=now()-interval '61 seconds' where id='remote'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let local = restarted.claim(Caller::Local, None).await.unwrap().unwrap();
    assert_eq!(local.track_id, second);
    // Node's release permits an expired token until recovery has fenced it.
    sqlx::query(
        "update track_analysis set lease_expires_at=now()-interval '1 second' where track_id=$1",
    )
    .bind(second)
    .execute(&pool)
    .await
    .unwrap();
    assert!(restarted.active(local.lease_id).await.unwrap().is_none());
    assert_eq!(
        restarted.release(local.lease_id, None).await.unwrap(),
        vec![second]
    );
    let forced = Coordinator::new(pool.clone(), true);
    assert!(forced.claim(Caller::Local, None).await.unwrap().is_none());
    let expired = forced.claim(Caller::Remote, None).await.unwrap().unwrap();
    sqlx::query("update track_analysis set lease_expires_at=now()-interval '1 second', attempts=1 where track_id=$1")
        .bind(second).execute(&pool).await.unwrap();
    let replacement = forced.claim(Caller::Remote, None).await.unwrap().unwrap();
    assert_eq!(replacement.track_id, second);
    assert_ne!(replacement.lease_id, expired.lease_id);
    assert!(forced.active(expired.lease_id).await.unwrap().is_none());
    assert!(forced
        .release(expired.lease_id, None)
        .await
        .unwrap()
        .is_empty());
    assert!(forced.active(replacement.lease_id).await.unwrap().is_some());
    assert_eq!(
        sqlx::query_scalar::<_, i32>("select attempts from track_analysis where track_id=$1")
            .bind(second)
            .fetch_one(&pool)
            .await
            .unwrap(),
        2
    );
    forced.release(replacement.lease_id, None).await.unwrap();

    // Two simultaneous slots across local/remote callers; empty primary is selected,
    // not replaced by the existing path (SQL COALESCE tests null, not emptiness).
    let third = insert_track(
        &pool,
        "ready",
        Some(""),
        Some("fallback"),
        2,
        "pending",
        -50,
    )
    .await;
    let mut v = controls();
    v["concurrency"] = json!(2);
    set_controls(&pool, &v).await;
    let mut tasks = Vec::new();
    for i in 0..10 {
        let c = restarted.clone();
        tasks.push(tokio::spawn(async move {
            c.claim(
                if i % 2 == 0 {
                    Caller::Local
                } else {
                    Caller::Remote
                },
                None,
            )
            .await
            .unwrap()
        }));
    }
    let mut claimed = Vec::new();
    for task in tasks {
        if let Some(lease) = task.await.unwrap() {
            claimed.push(lease);
        }
    }
    assert_eq!(claimed.len(), 2);
    assert_eq!(
        claimed
            .iter()
            .find(|l| l.track_id == third)
            .unwrap()
            .file_path,
        ""
    );
    assert!(claimed.iter().any(|l| l.track_id == second));
}

fn measured(version: i32) -> ValidatedAnalysis {
    let corpus: Vec<Value> = serde_json::from_str(include_str!("node-schema-corpus.json")).unwrap();
    let name = format!("v{version} baseline");
    let input = corpus.iter().find(|c| c["name"] == name).unwrap()["input"].clone();
    ValidatedAnalysis::from_json_str(&serde_json::to_string(&input).unwrap()).unwrap()
}

async fn exercise_finish(pool: &PgPool) {
    sqlx::query("update track_analysis set status='cancelled',lease_id=null,lease_expires_at=null")
        .execute(pool)
        .await
        .unwrap();
    set_controls(pool, &controls()).await;
    let coordinator = Coordinator::new(pool.clone(), false);
    coordinator
        .heartbeat("finish", WorkerMode::Local, Some("prior"), telemetry())
        .await
        .unwrap();
    let track = insert_track(pool, "ready", Some("fixture"), None, 2, "pending", -10).await;
    let stale = coordinator
        .claim(Caller::Local, Some("finish"))
        .await
        .unwrap()
        .unwrap();
    let v1 = measured(1);
    let v2 = measured(2);
    for error in [None, Some("")] {
        assert!(matches!(
            coordinator
                .finish(stale.lease_id, None, error, FinishMeta::default())
                .await,
            Err(FinishError::MissingResult)
        ));
    }
    assert!(coordinator
        .finish(
            Uuid::new_v4(),
            Some(&v1),
            None,
            FinishMeta {
                worker_id: Some("finish"),
                ..Default::default()
            }
        )
        .await
        .unwrap()
        .is_empty());
    sqlx::query(
        "update track_analysis set lease_expires_at=now()-interval '1 second' where track_id=$1",
    )
    .bind(track)
    .execute(pool)
    .await
    .unwrap();
    assert!(coordinator
        .finish(
            stale.lease_id,
            Some(&v1),
            None,
            FinishMeta {
                worker_id: Some("finish"),
                ..Default::default()
            }
        )
        .await
        .unwrap()
        .is_empty());
    let current = coordinator
        .claim(Caller::Local, Some("finish"))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(stale.lease_id, current.lease_id);
    assert!(coordinator
        .finish(
            stale.lease_id,
            Some(&v1),
            Some("late"),
            FinishMeta {
                worker_id: Some("finish"),
                ..Default::default()
            }
        )
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        coordinator
            .finish(
                current.lease_id,
                Some(&v1),
                Some(""),
                FinishMeta {
                    worker_id: Some("finish"),
                    duration_ms: Some(200.5),
                    engine_version: Some("measured-v1")
                }
            )
            .await
            .unwrap(),
        vec![track]
    );
    assert!(coordinator
        .finish(current.lease_id, Some(&v1), None, FinishMeta::default())
        .await
        .unwrap()
        .is_empty());
    let row = sqlx::query("select status,version,result,error,lease_id,lease_expires_at is null as lease_cleared from track_analysis where track_id=$1").bind(track).fetch_one(pool).await.unwrap();
    assert_eq!(row.get::<String, _>("status"), "complete");
    assert_eq!(row.get::<i32, _>("version"), 1);
    assert_eq!(row.get::<Value, _>("result"), *v1.as_json());
    assert_eq!(row.get::<Option<String>, _>("error").as_deref(), Some(""));
    assert!(row.get::<Option<Uuid>, _>("lease_id").is_none());
    assert!(row.get::<bool, _>("lease_cleared"));
    let row = sqlx::query("select completed_count,failed_count,avg_duration_ms,active_track_id,error,last_error,engine_version from analysis_workers where id='finish'").fetch_one(pool).await.unwrap();
    assert_eq!(row.get::<i32, _>("completed_count"), 1);
    assert_eq!(row.get::<i32, _>("failed_count"), 0);
    assert_eq!(row.get::<i32, _>("avg_duration_ms"), 201);
    assert!(row.get::<Option<Uuid>, _>("active_track_id").is_none());
    assert!(row.get::<Option<String>, _>("error").is_none());
    assert_eq!(
        row.get::<Option<String>, _>("last_error").as_deref(),
        Some("prior")
    );
    assert_eq!(row.get::<String, _>("engine_version"), "measured-v1");

    let second = insert_track(pool, "ready", Some("fixture2"), None, 2, "pending", -10).await;
    let lease = coordinator
        .claim(Caller::Remote, Some("finish"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lease.track_id, second);
    let c1 = coordinator.clone();
    let c2 = coordinator.clone();
    let r1 = v2.clone();
    let r2 = v2.clone();
    let task1 = tokio::spawn(async move {
        c1.finish(
            lease.lease_id,
            Some(&r1),
            None,
            FinishMeta {
                worker_id: Some("finish"),
                duration_ms: Some(300.4),
                engine_version: Some(""),
            },
        )
        .await
        .unwrap()
    });
    let task2 = tokio::spawn(async move {
        c2.finish(
            lease.lease_id,
            Some(&r2),
            None,
            FinishMeta {
                worker_id: Some("finish"),
                duration_ms: Some(300.4),
                engine_version: Some(""),
            },
        )
        .await
        .unwrap()
    });
    assert_eq!(task1.await.unwrap().len() + task2.await.unwrap().len(), 1);
    let row = sqlx::query("select completed_count,avg_duration_ms,engine_version from analysis_workers where id='finish'").fetch_one(pool).await.unwrap();
    assert_eq!(row.get::<i32, _>("completed_count"), 2);
    assert_eq!(row.get::<i32, _>("avg_duration_ms"), 251);
    assert_eq!(row.get::<String, _>("engine_version"), "measured-v1");
    let saved: Value = sqlx::query_scalar("select result from track_analysis where track_id=$1")
        .bind(second)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(saved, *v2.as_json());

    sqlx::query("update track_analysis set status='pending' where track_id=$1")
        .bind(second)
        .execute(pool)
        .await
        .unwrap();
    let failure = coordinator
        .claim(Caller::Local, Some("finish"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        coordinator
            .finish(
                failure.lease_id,
                None,
                Some("failure"),
                FinishMeta {
                    worker_id: Some("finish"),
                    ..Default::default()
                }
            )
            .await
            .unwrap(),
        vec![second]
    );
    let row = sqlx::query("select status,error,result from track_analysis where track_id=$1")
        .bind(second)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("status"), "failed");
    assert_eq!(row.get::<String, _>("error"), "failure");
    assert_eq!(row.get::<Value, _>("result"), *v2.as_json());
    let row = sqlx::query("select failed_count,last_error from analysis_workers where id='finish'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(row.get::<i32, _>("failed_count"), 1);
    assert_eq!(row.get::<String, _>("last_error"), "failure");

    sqlx::query("update track_analysis set status='pending' where track_id=$1")
        .bind(second)
        .execute(pool)
        .await
        .unwrap();
    let failure = coordinator
        .claim(Caller::Local, None)
        .await
        .unwrap()
        .unwrap();
    coordinator
        .finish(
            failure.lease_id,
            Some(&v1),
            Some("failed with data"),
            FinishMeta::default(),
        )
        .await
        .unwrap();
    let row = sqlx::query("select status,version,result from track_analysis where track_id=$1")
        .bind(second)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("status"), "failed");
    assert_eq!(row.get::<i32, _>("version"), 1);
    assert_eq!(row.get::<Value, _>("result"), *v1.as_json());

    // Node commits the track before updating telemetry; telemetry errors do not roll it back.
    sqlx::query("update track_analysis set status='pending',version=2 where track_id=$1")
        .bind(second)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("update analysis_workers set completed_count=2147483647 where id='finish'")
        .execute(pool)
        .await
        .unwrap();
    let lease = coordinator
        .claim(Caller::Local, Some("finish"))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        coordinator
            .finish(
                lease.lease_id,
                Some(&v2),
                None,
                FinishMeta {
                    worker_id: Some("finish"),
                    ..Default::default()
                }
            )
            .await,
        Err(FinishError::Database(_))
    ));
    let status: String = sqlx::query_scalar("select status from track_analysis where track_id=$1")
        .bind(second)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(status, "complete");
    assert!(coordinator
        .finish(lease.lease_id, Some(&v2), None, FinishMeta::default())
        .await
        .unwrap()
        .is_empty());

    sqlx::query("update track_analysis set status='pending' where track_id=$1")
        .bind(second)
        .execute(pool)
        .await
        .unwrap();
    let cancelled = coordinator
        .claim(Caller::Local, None)
        .await
        .unwrap()
        .unwrap();
    sqlx::query("update track_analysis set status='cancelled',lease_id=null,lease_expires_at=null where track_id=$1").bind(second).execute(pool).await.unwrap();
    assert!(coordinator
        .finish(cancelled.lease_id, Some(&v2), None, FinishMeta::default())
        .await
        .unwrap()
        .is_empty());
    sqlx::query(
        "update analysis_workers set completed_count=2,avg_duration_ms=251 where id='finish'",
    )
    .execute(pool)
    .await
    .unwrap();
    for duration in [f64::NAN, f64::INFINITY, -1.0] {
        sqlx::query("update track_analysis set status='pending',version=2 where track_id=$1")
            .bind(second)
            .execute(pool)
            .await
            .unwrap();
        let lease = coordinator
            .claim(Caller::Local, Some("finish"))
            .await
            .unwrap()
            .unwrap();
        coordinator
            .finish(
                lease.lease_id,
                Some(&v2),
                None,
                FinishMeta {
                    worker_id: Some("finish"),
                    duration_ms: Some(duration),
                    engine_version: None,
                },
            )
            .await
            .unwrap();
    }
    let row = sqlx::query(
        "select completed_count,avg_duration_ms from analysis_workers where id='finish'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(row.get::<i32, _>("completed_count"), 5);
    assert_eq!(row.get::<i32, _>("avg_duration_ms"), 251);
}

async fn lock_analysis_row(
    pool: &PgPool,
    track: Uuid,
) -> (sqlx::Transaction<'_, sqlx::Postgres>, i32) {
    let mut tx = pool.begin().await.unwrap();
    let pid = sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query("select track_id from track_analysis where track_id=$1 for update")
        .bind(track)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    (tx, pid)
}

async fn wait_for_blocked_query(pool: &PgPool, blocker_pid: i32, query_fragment: &str) -> i32 {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let blocked_pid: Option<i32> = sqlx::query_scalar(
                "select pid from pg_stat_activity where datname=current_database() and wait_event_type='Lock' and $1 = any(pg_blocking_pids(pid)) and position($2 in query) > 0 limit 1",
            )
            .bind(blocker_pid)
            .bind(query_fragment)
            .fetch_optional(pool)
            .await
            .unwrap();
            if let Some(pid) = blocked_pid {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("query must block on the held lock")
}

fn spawn_finish(
    coordinator: Coordinator,
    lease_id: Uuid,
    result: Option<ValidatedAnalysis>,
    error: Option<&'static str>,
) -> tokio::task::JoinHandle<Result<Vec<Uuid>, FinishError>> {
    tokio::spawn(async move {
        coordinator
            .finish(
                lease_id,
                result.as_ref(),
                error,
                FinishMeta {
                    worker_id: Some("finish-lock-test"),
                    duration_ms: Some(12.0),
                    engine_version: Some("lock-fixture"),
                },
            )
            .await
    })
}

async fn exercise_finish_lock_fencing(pool: &PgPool) {
    let coordinator = Coordinator::new(pool.clone(), false);
    let track = insert_track(pool, "ready", Some("lock-fixture"), None, 1, "running", 0).await;
    let v1 = measured(1);
    let v2 = measured(2);
    let mut worker = telemetry();
    worker.active_track_id = Some(Some(track));
    coordinator
        .heartbeat("finish-lock-test", WorkerMode::Local, Some("prior"), worker)
        .await
        .unwrap();
    let worker_state = || async {
        sqlx::query_scalar::<_, Value>(
            "select to_jsonb(w) from analysis_workers w where id='finish-lock-test'",
        )
        .fetch_one(pool)
        .await
        .unwrap()
    };

    let expired = Uuid::new_v4();
    sqlx::query("update track_analysis set lease_id=$1, lease_expires_at=clock_timestamp()+interval '5 seconds', result=$2, error='preserved' where track_id=$3")
        .bind(expired).bind(sqlx::types::Json(v1.as_json())).bind(track).execute(pool).await.unwrap();
    let original_job: Value =
        sqlx::query_scalar("select to_jsonb(a) from track_analysis a where track_id=$1")
            .bind(track)
            .fetch_one(pool)
            .await
            .unwrap();
    let original_worker = worker_state().await;
    let (lock, blocker_pid) = lock_analysis_row(pool, track).await;
    let pending = spawn_finish(coordinator.clone(), expired, Some(v2.clone()), None);
    wait_for_blocked_query(pool, blocker_pid, "track_analysis").await;
    let valid: bool = sqlx::query_scalar(
        "select lease_expires_at > clock_timestamp() from track_analysis where track_id=$1",
    )
    .bind(track)
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(valid, "finish must start waiting before the lease expires");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let expired: bool = sqlx::query_scalar(
                "select lease_expires_at <= clock_timestamp() from track_analysis where track_id=$1",
            )
            .bind(track)
            .fetch_one(pool)
            .await
            .unwrap();
            if expired {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("held lease should expire");
    lock.commit().await.unwrap();
    assert!(pending.await.unwrap().unwrap().is_empty());
    let after_expiry: Value =
        sqlx::query_scalar("select to_jsonb(a) from track_analysis a where track_id=$1")
            .bind(track)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(after_expiry, original_job);
    assert_eq!(worker_state().await, original_worker);

    let old_token = Uuid::new_v4();
    let replacement = Uuid::new_v4();
    sqlx::query("update track_analysis set lease_id=$1,lease_expires_at=clock_timestamp()+interval '1 minute' where track_id=$2")
        .bind(old_token).bind(track).execute(pool).await.unwrap();
    let (mut lock, blocker_pid) = lock_analysis_row(pool, track).await;
    let pending = spawn_finish(coordinator.clone(), old_token, None, Some("late failure"));
    wait_for_blocked_query(pool, blocker_pid, "track_analysis").await;
    sqlx::query("update track_analysis set lease_id=$1 where track_id=$2")
        .bind(replacement)
        .bind(track)
        .execute(&mut *lock)
        .await
        .unwrap();
    lock.commit().await.unwrap();
    assert!(pending.await.unwrap().unwrap().is_empty());
    let row = sqlx::query(
        "select status,version,result,error,lease_id from track_analysis where track_id=$1",
    )
    .bind(track)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("status"), "running");
    assert_eq!(row.get::<i32, _>("version"), 1);
    assert_eq!(row.get::<Value, _>("result"), *v1.as_json());
    assert_eq!(row.get::<String, _>("error"), "preserved");
    assert_eq!(row.get::<Uuid, _>("lease_id"), replacement);
    assert_eq!(worker_state().await, original_worker);

    let (lock, blocker_pid) = lock_analysis_row(pool, track).await;
    let pending = spawn_finish(coordinator.clone(), replacement, Some(v2.clone()), None);
    wait_for_blocked_query(pool, blocker_pid, "track_analysis").await;
    lock.commit().await.unwrap();
    assert_eq!(pending.await.unwrap().unwrap(), vec![track]);
    let row =
        sqlx::query("select status,version,result,lease_id from track_analysis where track_id=$1")
            .bind(track)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(row.get::<String, _>("status"), "complete");
    assert_eq!(row.get::<i32, _>("version"), 2);
    assert_eq!(row.get::<Value, _>("result"), *v2.as_json());
    assert!(row.get::<Option<Uuid>, _>("lease_id").is_none());
    let completed_worker = worker_state().await;
    assert_eq!(completed_worker["completed_count"], 1);
    assert_eq!(completed_worker["failed_count"], 0);
    assert!(completed_worker["active_track_id"].is_null());

    let cancelled = Uuid::new_v4();
    sqlx::query("update track_analysis set status='running',version=1,result=$1,error='preserved',lease_id=$2,lease_expires_at=clock_timestamp()+interval '1 minute' where track_id=$3")
        .bind(sqlx::types::Json(v1.as_json())).bind(cancelled).bind(track).execute(pool).await.unwrap();
    let (mut lock, blocker_pid) = lock_analysis_row(pool, track).await;
    let pending = spawn_finish(coordinator, cancelled, None, Some("late failure"));
    wait_for_blocked_query(pool, blocker_pid, "track_analysis").await;
    sqlx::query("update track_analysis set status='cancelled',lease_id=null,lease_expires_at=null where track_id=$1")
        .bind(track).execute(&mut *lock).await.unwrap();
    lock.commit().await.unwrap();
    assert!(pending.await.unwrap().unwrap().is_empty());
    let row = sqlx::query(
        "select status,version,result,error,lease_id from track_analysis where track_id=$1",
    )
    .bind(track)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("status"), "cancelled");
    assert_eq!(row.get::<i32, _>("version"), 1);
    assert_eq!(row.get::<Value, _>("result"), *v1.as_json());
    assert_eq!(row.get::<String, _>("error"), "preserved");
    assert!(row.get::<Option<Uuid>, _>("lease_id").is_none());
    assert_eq!(worker_state().await, completed_worker);
}

async fn lock_admission(pool: &PgPool) -> (sqlx::Transaction<'_, sqlx::Postgres>, i32) {
    let mut tx = pool.begin().await.unwrap();
    let pid = sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query("select pg_advisory_xact_lock(35051001)")
        .execute(&mut *tx)
        .await
        .unwrap();
    (tx, pid)
}

async fn exercise_claim_control_fencing(pool: &PgPool) {
    sqlx::query("update track_analysis set status='cancelled',lease_id=null,lease_expires_at=null")
        .execute(pool)
        .await
        .unwrap();
    let coordinator = Coordinator::new(pool.clone(), false);
    let pending_track =
        insert_track(pool, "ready", Some("claim-fixture"), None, 2, "pending", 0).await;
    let busy_track = insert_track(pool, "ready", Some("busy-fixture"), None, 2, "running", 0).await;
    sqlx::query("update track_analysis set lease_id=$1,lease_expires_at=clock_timestamp()-interval '1 second' where track_id=$2")
        .bind(Uuid::new_v4()).bind(busy_track).execute(pool).await.unwrap();

    let mut setting = controls();
    setting["concurrency"] = json!(2);
    set_controls(pool, &setting).await;
    let (lock, blocker_pid) = lock_admission(pool).await;
    let c = coordinator.clone();
    let pending = tokio::spawn(async move { c.claim(Caller::Local, None).await });
    wait_for_blocked_query(pool, blocker_pid, "pg_advisory_xact_lock(35051001)").await;
    setting["paused"] = json!(true);
    set_controls(pool, &setting).await;
    lock.commit().await.unwrap();
    assert!(pending.await.unwrap().unwrap().is_none());
    let row = sqlx::query("select status,attempts from track_analysis where track_id=$1")
        .bind(pending_track)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("status"), "pending");
    assert_eq!(row.get::<i32, _>("attempts"), 0);
    let status: String = sqlx::query_scalar("select status from track_analysis where track_id=$1")
        .bind(busy_track)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(
        status, "running",
        "paused admission must not recover expired jobs"
    );

    sqlx::query("update track_analysis set lease_expires_at=clock_timestamp()+interval '1 minute' where track_id=$1")
        .bind(busy_track).execute(pool).await.unwrap();
    setting["paused"] = json!(false);
    set_controls(pool, &setting).await;
    let (lock, blocker_pid) = lock_admission(pool).await;
    let c = coordinator.clone();
    let pending = tokio::spawn(async move { c.claim(Caller::Local, None).await });
    wait_for_blocked_query(pool, blocker_pid, "pg_advisory_xact_lock(35051001)").await;
    setting["concurrency"] = json!(1);
    set_controls(pool, &setting).await;
    lock.commit().await.unwrap();
    assert!(pending.await.unwrap().unwrap().is_none());
    let status: String = sqlx::query_scalar("select status from track_analysis where track_id=$1")
        .bind(pending_track)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(status, "pending");

    setting["concurrency"] = json!(2);
    set_controls(pool, &setting).await;
    let (lock, blocker_pid) = lock_admission(pool).await;
    let c = coordinator.clone();
    let pending = tokio::spawn(async move { c.claim(Caller::Local, None).await });
    wait_for_blocked_query(pool, blocker_pid, "pg_advisory_xact_lock(35051001)").await;
    setting["concurrency"] = json!(3);
    setting["timeoutSec"] = json!(10);
    set_controls(pool, &setting).await;
    lock.commit().await.unwrap();
    let lease = pending.await.unwrap().unwrap().unwrap();
    assert_eq!(lease.track_id, pending_track);
    assert_eq!(lease.controls.concurrency, 3);
    assert_eq!(lease.controls.timeout_sec, 10);
    let remaining: f64 = sqlx::query_scalar("select extract(epoch from lease_expires_at-clock_timestamp())::float8 from track_analysis where track_id=$1")
        .bind(pending_track).fetch_one(pool).await.unwrap();
    assert!(remaining > 120.0 && remaining <= 130.0);
    coordinator.release(lease.lease_id, None).await.unwrap();

    setting["concurrency"] = json!(2);
    set_controls(pool, &setting).await;
    let (lock, blocker_pid) = lock_admission(pool).await;
    let c = coordinator.clone();
    let pending = tokio::spawn(async move { c.claim(Caller::Local, None).await });
    wait_for_blocked_query(pool, blocker_pid, "pg_advisory_xact_lock(35051001)").await;
    setting["executionMode"] = json!("remote-only");
    set_controls(pool, &setting).await;
    lock.commit().await.unwrap();
    assert!(pending.await.unwrap().unwrap().is_none());
    let remote = coordinator
        .claim(Caller::Remote, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remote.track_id, pending_track);
    assert_eq!(remote.controls.execution_mode, ExecutionMode::RemoteOnly);
    coordinator.release(remote.lease_id, None).await.unwrap();
    set_controls(pool, &controls()).await;
}

async fn exercise_settings_write_fencing(pool: &PgPool) {
    for missing in [false, true] {
        sqlx::query(
            "update track_analysis set status='cancelled',lease_id=null,lease_expires_at=null",
        )
        .execute(pool)
        .await
        .unwrap();
        let mut initial = controls();
        if missing {
            sqlx::query("delete from analysis_settings where id='global'")
                .execute(pool)
                .await
                .unwrap();
        } else {
            initial["concurrency"] = json!(2);
            initial["timeoutSec"] = json!(47);
            initial["custom"] = json!({"preserve": "configured"});
            set_controls(pool, &initial).await;
        }
        let first =
            insert_track(pool, "ready", Some("settings-first"), None, 2, "pending", 1).await;
        let second = insert_track(
            pool,
            "ready",
            Some("settings-second"),
            None,
            2,
            "pending",
            2,
        )
        .await;
        let worker_id = if missing {
            "settings-missing"
        } else {
            "settings-existing"
        };
        let caller = if missing {
            Caller::Remote
        } else {
            Caller::Local
        };
        let mode = if missing {
            WorkerMode::Remote
        } else {
            WorkerMode::Local
        };
        let coordinator = Coordinator::new(pool.clone(), missing);
        coordinator
            .heartbeat(worker_id, mode, None, telemetry())
            .await
            .unwrap();

        let mut worker_lock = pool.begin().await.unwrap();
        let worker_pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
            .fetch_one(&mut *worker_lock)
            .await
            .unwrap();
        sqlx::query("select id from analysis_workers where id=$1 for update")
            .bind(worker_id)
            .fetch_one(&mut *worker_lock)
            .await
            .unwrap();
        let c = coordinator.clone();
        let claim = tokio::spawn(async move { c.claim(caller, Some(worker_id)).await });
        let claim_pid = wait_for_blocked_query(
            pool,
            worker_pid,
            "update analysis_workers set active_track_id",
        )
        .await;
        let visible: Option<Value> =
            sqlx::query_scalar("select controls from analysis_settings where id='global'")
                .fetch_optional(pool)
                .await
                .unwrap();
        if missing {
            assert!(visible.is_none());
        } else {
            assert_eq!(visible.as_ref(), Some(&initial));
        }

        let writer_pool = pool.clone();
        let mut paused = initial.clone();
        paused["paused"] = json!(true);
        let pause_value = paused.clone();
        let writer = tokio::spawn(async move {
            if missing {
                sqlx::query_scalar::<_, Value>("insert into analysis_settings (id,controls) values ('global',$1) on conflict (id) do update set controls=jsonb_set(analysis_settings.controls,'{paused}','true'::jsonb) returning controls")
                    .bind(sqlx::types::Json(pause_value))
                    .fetch_one(&writer_pool).await
            } else {
                sqlx::query_scalar::<_, Value>("update analysis_settings set controls=jsonb_set(controls,'{paused}','true'::jsonb) where id='global' returning controls")
                    .fetch_one(&writer_pool).await
            }
        });
        wait_for_blocked_query(pool, claim_pid, "analysis_settings").await;
        assert!(!writer.is_finished());
        worker_lock.commit().await.unwrap();
        let lease = tokio::time::timeout(Duration::from_secs(10), claim)
            .await
            .expect("admission should finish after worker unlock")
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(lease.track_id, first);
        assert_eq!(lease.controls, Controls::from_json(Some(&initial), missing));
        let stored = tokio::time::timeout(Duration::from_secs(10), writer)
            .await
            .expect("pause should finish after admission commits")
            .unwrap()
            .unwrap();
        assert_eq!(stored, paused);
        assert_eq!(stored["executionMode"], "hybrid");

        assert_eq!(
            coordinator
                .release(lease.lease_id, Some(worker_id))
                .await
                .unwrap(),
            vec![first]
        );
        assert!(coordinator.claim(caller, None).await.unwrap().is_none());
        let row: (String, i32) =
            sqlx::query_as("select status,attempts from track_analysis where track_id=$1")
                .bind(second)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(row, ("pending".to_string(), 0));
    }

    sqlx::query("update track_analysis set status='cancelled',lease_id=null,lease_expires_at=null")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("delete from analysis_settings where id='global'")
        .execute(pool)
        .await
        .unwrap();
    let track = insert_track(
        pool,
        "ready",
        Some("settings-writer-first"),
        None,
        2,
        "pending",
        0,
    )
    .await;
    let mut paused = controls();
    paused["paused"] = json!(true);
    let mut writer = pool.begin().await.unwrap();
    let writer_pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(&mut *writer)
        .await
        .unwrap();
    sqlx::query("insert into analysis_settings (id,controls) values ('global',$1)")
        .bind(sqlx::types::Json(&paused))
        .execute(&mut *writer)
        .await
        .unwrap();
    let coordinator = Coordinator::new(pool.clone(), false);
    let c = coordinator.clone();
    let claim = tokio::spawn(async move { c.claim(Caller::Local, None).await });
    wait_for_blocked_query(pool, writer_pid, "insert into analysis_settings").await;
    writer.commit().await.unwrap();
    assert!(tokio::time::timeout(Duration::from_secs(10), claim)
        .await
        .expect("admission should finish after settings insert commits")
        .unwrap()
        .unwrap()
        .is_none());
    let row: (String, i32) =
        sqlx::query_as("select status,attempts from track_analysis where track_id=$1")
            .bind(track)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(row, ("pending".to_string(), 0));
    let stored: Value =
        sqlx::query_scalar("select controls from analysis_settings where id='global'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(stored, paused);
    set_controls(pool, &controls()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn isolated_migrated_postgres() {
    let url = match std::env::var("ANALYSIS_TEST_ADMIN_URL") {
        Ok(url) => Some(url),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => panic!("analysis test admin URL is not UTF-8"),
    };
    let password_file = std::env::var_os("ANALYSIS_TEST_PGPASSWORD_FILE");
    let admin_options = match (url, password_file) {
        (Some(_), Some(_)) => panic!("configure only one analysis PostgreSQL test mode"),
        (Some(url), None) => {
            let allow_create = std::env::var("ANALYSIS_TEST_ALLOW_CREATE").as_deref() == Ok("1");
            admin_url_options(&url, allow_create).expect("unsafe analysis test configuration")
        }
        (None, Some(password_file)) => {
            let password = std::fs::read_to_string(password_file).expect("read password file");
            PgConnectOptions::from_str("postgres://ubuntu@127.0.0.1:55439/postgres")
                .unwrap()
                .password(password.trim())
        }
        (None, None) => {
            assert!(
                std::env::var_os("ANALYSIS_TEST_ALLOW_CREATE").is_none(),
                "ANALYSIS_TEST_ALLOW_CREATE requires ANALYSIS_TEST_ADMIN_URL"
            );
            eprintln!("PostgreSQL integration skipped: configure an analysis test database");
            return;
        }
    };
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(admin_options.clone())
        .await
        .unwrap();
    let name = format!("analysis_rs_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("create database \"{name}\" template template0"))
        .execute(&admin)
        .await
        .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(20)
        .connect_with(admin_options.database(&name))
        .await;
    let pool = match pool {
        Ok(pool) => pool,
        Err(_) => {
            sqlx::query(&format!("drop database \"{name}\" with (force)"))
                .execute(&admin)
                .await
                .expect("drop created test database");
            panic!("could not connect to created test database");
        }
    };
    let test_pool = pool.clone();
    let outcome = tokio::spawn(async move {
        mint_bootstrap::migrate(&test_pool)
            .await
            .expect("apply application migrations");
        exercise(test_pool.clone()).await;
        exercise_finish(&test_pool).await;
        exercise_finish_lock_fencing(&test_pool).await;
        exercise_claim_control_fencing(&test_pool).await;
        exercise_settings_write_fencing(&test_pool).await;
        backfill_suite::exercise(&test_pool).await;
        maintenance_suite::exercise(&test_pool).await;
    })
    .await;
    pool.close().await;
    sqlx::query(&format!("drop database \"{name}\" with (force)"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
    outcome.expect("integration test failed");
}
