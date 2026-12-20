#[path = "../src/discovery.rs"]
mod discovery;
#[allow(dead_code)]
#[path = "../src/local_track.rs"]
mod local_track;
#[allow(dead_code)]
#[path = "../src/playback_queue.rs"]
mod playback_queue;
#[allow(dead_code)]
#[path = "../src/song_sort.rs"]
mod song_sort;
#[path = "../src/recommend.rs"]
mod recommend;
#[allow(dead_code)]
#[path = "../src/taste.rs"]
mod taste;

use anyhow::{ensure, Context, Result};
use discovery::discover;
use futures_util::FutureExt;
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::path::Path;
use uuid::Uuid;

fn test_url(input: &str) -> Result<url::Url> {
    let url = url::Url::parse(input).map_err(|_| anyhow::anyhow!("invalid test database URL"))?;
    let authority = input
        .split_once("://")
        .map(|(_, v)| v.split('/').next().unwrap_or(""))
        .and_then(|v| v.rsplit('@').next())
        .unwrap_or("");
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && host == "127.0.0.1"
            && (port.is_empty() || port.bytes().all(|b| b.is_ascii_digit()))
            && url.host_str() == Some("127.0.0.1")
            && url.path() == "/mint_library_test"
            && url.query().is_none()
            && url.fragment().is_none(),
        "invalid discovery test database target"
    );
    Ok(url)
}

#[test]
fn url_is_strictly_local() {
    for bad in [
        "postgres://u:p@localhost/mint_library_test",
        "postgres://u:p@127.1/mint_library_test",
        "postgres://u:p@127.0.0.1/mint_library_test_other",
        "postgres://u:p@127.0.0.1/mint_library_test?host=remote",
    ] {
        assert!(test_url(bad).is_err());
    }
    assert!(test_url("postgres://u:p@127.0.0.1/mint_library_test").is_ok());
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

async fn exercise(pool: &PgPool) -> Result<()> {
    let root = Path::new("/synthetic/music");
    let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('discovery-a@example.invalid','A','x'),('discovery-b@example.invalid','B','x') RETURNING id").fetch_all(pool).await?;
    let (a, b) = (users[0], users[1]);
    let ids: Vec<Uuid> = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,duration_sec,stage,existing_library_key,existing_file_path,created_at) VALUES
          ('seed','Artist','Album',12,'ready','mint-fs:seed.mp3','/synthetic/music/seed.mp3',now()-interval '10 days'),
          ('related','Artist','Album',15,'ready','mint-fs:related.flac','/synthetic/music/related.flac',now()-interval '2 days'),
          ('old','Other',NULL,NULL,'analyzing','mint-fs:old.wav','/synthetic/music/old.wav',now()-interval '3 days'),
          ('new','Other',NULL,2,'ready','mint-fs:new.ogg','/synthetic/music/new.ogg',now()),
          ('excluded','Other',NULL,2,'ready','mint-fs:excluded.mp3','/synthetic/music/excluded.mp3',now()+interval '1 day'),
          ('unsafe','Other',NULL,2,'ready','mint-fs:../unsafe.mp3','/synthetic/music/../unsafe.mp3',now()+interval '2 days'),
          ('outside','Other',NULL,2,'ready','mint-fs:outside.mp3','/elsewhere/outside.mp3',now()+interval '3 days'),
          ('override','Other',NULL,2,'ready','mint-fs:override.mp3','/synthetic/music/override.mp3',now()+interval '4 days'),
          ('bad progress','Other',NULL,2,'ready','mint-fs:bad-progress.mp3','/synthetic/music/bad-progress.mp3',now()+interval '5 days')
          RETURNING id").fetch_all(pool).await?;
    sqlx::query("UPDATE tracks SET file_path='/outside.mp3' WHERE id=$1")
        .bind(ids[7])
        .execute(pool)
        .await?;
    sqlx::query("UPDATE tracks SET progress='NaN'::real WHERE id=$1")
        .bind(ids[8])
        .execute(pool)
        .await?;
    let (seed, related, old, new, excluded) = (ids[0], ids[1], ids[2], ids[3], ids[4]);
    sqlx::query("INSERT INTO music_likes(user_id,track_id) VALUES ($1,$3),($2,$4)")
        .bind(a)
        .bind(b)
        .bind(seed)
        .bind(old)
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO music_exclusions(user_id,track_id) VALUES ($1,$2)")
        .bind(a)
        .bind(excluded)
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO music_history(user_id,track_id,listened_ms,created_at) VALUES
            ($1,$3,60000,now()-interval '30 days'),($1,$4,60000,now()-interval '20 days'),
            ($1,$4,60000,now()-interval '1 day'),($2,$5,60000,now()-interval '50 days'),
            ($1,$6,60000,now()-interval '40 days')",
    )
    .bind(a)
    .bind(b)
    .bind(old)
    .bind(seed)
    .bind(new)
    .bind(excluded)
    .execute(pool)
    .await?;
    // A privacy boundary controls future writes, not previously saved history.
    sqlx::query("INSERT INTO music_preferences(user_id,private_session,history_after) VALUES($1,true,now())")
            .bind(a).execute(pool).await?;
    let recent = discover(pool, a, root, None, "recent", &[], 50).await?;
    assert_eq!(
        recent.items.iter().map(|x| x.track.id).collect::<Vec<_>>(),
        vec![new, related, old, seed]
    );
    let json = serde_json::to_value(&recent)?;
    assert_eq!(json["items"][0]["item"]["type"], "track");
    assert_eq!(json["items"][0]["item"]["duration"], 2000);
    assert!(json["items"][0]["track"]["updatedAt"]
        .as_str()
        .unwrap()
        .ends_with('Z'));
    assert!(json["items"][0]["track"]["youtubeVideoId"].is_null());
    let rediscover = discover(pool, a, root, None, "rediscover", &[], 50).await?;
    assert_eq!(
        rediscover
            .items
            .iter()
            .map(|x| x.track.id)
            .collect::<Vec<_>>(),
        vec![old]
    );
    assert!(rediscover.items[0].reason.starts_with("Last played "));
    assert_eq!(
        discover(pool, b, root, None, "rediscover", &[], 50)
            .await?
            .items[0]
            .track
            .id,
        new
    );
    let mix = discover(pool, a, root, None, "for-you", &[], 50).await?;
    assert_eq!(mix.items[0].track.id, related);
    assert!(mix.items[0].reason.contains("same album"));
    assert!(!mix
        .items
        .iter()
        .any(|x| x.track.id == seed || x.track.id == excluded));
    let explicit = discover(pool, b, root, None, "for-you", &[seed], 1).await?;
    assert_eq!(explicit.items[0].track.id, related);
    let duplicate = discover(pool, b, root, None, "for-you", &[seed, seed], 1).await?;
    assert_eq!(duplicate.items[0].track.id, related);
    assert_eq!(
        discover(pool, a, root, None, "recent", &[], 1)
            .await?
            .items
            .len(),
        1
    );
    for mode in ["radio", "sonic", "unknown"] {
        assert_eq!(
            discover(pool, a, root, None, mode, &[], 50)
                .await
                .unwrap_err()
                .status,
            400
        );
    }
    let analysis = |vector: [f64; 2], bpm: f64, key: &str| {
        serde_json::json!({"version":2,"similarity":{"vector":vector,"confidence":0.9},
            "tempo":{"bpm":bpm,"confidence":0.8},"key":{"camelot":key,"confidence":0.8}})
    };
    for (track, result) in [
        (seed, analysis([1.0, 0.0], 120.0, "8A")),
        (related, analysis([0.9, 0.1], 122.0, "9A")),
        (new, analysis([0.0, 1.0], 90.0, "3B")),
    ] {
        sqlx::query("INSERT INTO track_analysis(track_id,version,status,result) VALUES ($1,2,'complete',$2::jsonb)")
            .bind(track)
            .bind(result.to_string())
            .execute(pool)
            .await?;
    }
    let sonic = discover(pool, a, root, None, "sonic", &[seed], 50).await?;
    let order = sonic.items.iter().map(|x| x.track.id).collect::<Vec<_>>();
    assert_eq!(order, vec![related, new]);
    assert_eq!(sonic.items[0].reason, "Similar measured timbre and energy");
    let radio = discover(pool, a, root, None, "radio", &[seed], 50).await?;
    assert_eq!(radio.items[0].track.id, related);
    assert!(radio.items.iter().all(|x| x.reason.contains("Flows")));
    // `new` is the slow one; `old` was never measured.
    let set = [new, old, seed, related];
    let smooth = discovery::arrange(pool, a, &set[2..], recommend::Flow::Smooth, 2).await?;
    assert_eq!(smooth, [seed, related]);
    sqlx::query("UPDATE track_analysis SET result=result||jsonb_build_object('attributes',jsonb_build_object('energy',(result->'tempo'->>'bpm')::float8/200))")
        .execute(pool).await?;
    let build = discovery::arrange(pool, a, &set, recommend::Flow::Build, 3).await?;
    assert_eq!(build, [new, seed, related]);
    let unanalyzed = discover(pool, a, root, None, "sonic", &[old], 50).await?;
    assert!(unanalyzed.items.is_empty() && unanalyzed.explanation.contains("aren’t ready"));
    let fallback = discover(pool, b, root, None, "radio", &[old], 50).await?;
    assert!(!fallback.items.is_empty());
    assert!(fallback.items.iter().all(|x| !x.reason.contains("Flows")));
    sqlx::query("DELETE FROM track_analysis")
        .execute(pool)
        .await?;
    assert_eq!(
        discover(pool, a, root, None, "recent", &[seed], 50)
            .await
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        discover(pool, a, root, None, "for-you", &[], 51)
            .await
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        discover(pool, a, root, None, "for-you", &[seed; 21], 50)
            .await
            .unwrap_err()
            .status,
        400
    );

    let acquired_root = Path::new("/synthetic/acquired");
    let acquired: Vec<Uuid> = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,stage,file_path,existing_file_path,existing_library_key,detail,source,youtube_video_id,created_at) VALUES
        ('acquired','Artist','Album','ready','/synthetic/acquired/one.mp3',NULL,NULL,'/private/provider', 'cobalt','provider-id',now()+interval '10 days'),
        ('fallback','Other',NULL,'analyzing',NULL,'/synthetic/acquired/two.flac',NULL,NULL,NULL,NULL,now()+interval '9 days'),
        ('bad override','Other',NULL,'ready','/outside.wav','/synthetic/music/valid.wav','mint-fs:valid.wav',NULL,NULL,NULL,now()+interval '8 days'),
        ('bad traversal','Other',NULL,'ready','/synthetic/acquired/../escape.mp3',NULL,NULL,NULL,NULL,NULL,now()+interval '7 days'),
        ('bad extension','Other',NULL,'ready','/synthetic/acquired/file.txt',NULL,NULL,NULL,NULL,NULL,now()+interval '6 days'),
        ('unfinished','Other',NULL,'queued','/synthetic/acquired/queued.mp3',NULL,NULL,NULL,NULL,NULL,now()+interval '5 days')
        RETURNING id").fetch_all(pool).await?;
    let recent = discover(pool, a, root, Some(acquired_root), "recent", &[], 50).await?;
    let ids = recent.items.iter().map(|x| x.track.id).collect::<Vec<_>>();
    assert_eq!(ids, vec![acquired[0], acquired[1], new, related, old, seed]);
    let json = serde_json::to_string(&recent)?;
    assert!(
        !json.contains("/synthetic/")
            && !json.contains("/private/")
            && !json.contains("provider-id")
            && !json.contains("cobalt")
    );
    let mixed = discover(pool, a, root, Some(acquired_root), "for-you", &[seed], 50).await?;
    assert!(mixed
        .items
        .iter()
        .any(|x| x.track.id == acquired[0] && x.reason.contains("same album")));
    sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms,created_at) VALUES ($1,$3,60000,now()-interval '60 days'),($2,$4,60000,now()-interval '70 days')")
        .bind(a).bind(b).bind(acquired[0]).bind(acquired[1]).execute(pool).await?;
    sqlx::query("INSERT INTO music_exclusions(user_id,track_id) VALUES ($1,$2)")
        .bind(a)
        .bind(acquired[1])
        .execute(pool)
        .await?;
    let old_a = discover(pool, a, root, Some(acquired_root), "rediscover", &[], 50).await?;
    assert_eq!(
        old_a.items.iter().map(|x| x.track.id).collect::<Vec<_>>(),
        vec![acquired[0], old]
    );
    let old_b = discover(pool, b, root, Some(acquired_root), "rediscover", &[], 50).await?;
    assert_eq!(
        old_b.items.iter().map(|x| x.track.id).collect::<Vec<_>>(),
        vec![acquired[1], new]
    );
    assert_eq!(
        discover(pool, a, root, Some(acquired_root), "recent", &[], 1)
            .await?
            .items[0]
            .track
            .id,
        acquired[0]
    );
    assert!(!discover(pool, a, root, None, "recent", &[], 50)
        .await?
        .items
        .iter()
        .any(|x| acquired.contains(&x.track.id)));
    assert_eq!(
        discover(
            pool,
            a,
            root,
            Some(Path::new("/synthetic/music/nested")),
            "recent",
            &[],
            50
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    let private: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,source,stage,existing_library_key,existing_file_path) VALUES ('Private','Artist','upload','ready','mint-fs:private.mp3','/synthetic/music/private.mp3') RETURNING id").fetch_one(pool).await?;
    let orphan: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,source,stage,existing_library_key,existing_file_path) VALUES ('Orphan','Artist','upload','ready','mint-fs:orphan.mp3','/synthetic/music/orphan.mp3') RETURNING id").fetch_one(pool).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'upload')")
        .bind(a)
        .bind(private)
        .execute(pool)
        .await?;
    let own = discover(pool, a, root, None, "recent", &[], 50).await?;
    let other = discover(pool, b, root, None, "recent", &[], 50).await?;
    assert!(own.items.iter().any(|item| item.track.id == private));
    assert!(!own.items.iter().any(|item| item.track.id == orphan));
    assert!(!other
        .items
        .iter()
        .any(|item| item.track.id == private || item.track.id == orphan));
    Ok(())
}

#[tokio::test]
#[ignore = "requires API_TEST_DATABASE_URL and CREATE DATABASE privileges"]
async fn real_discovery_contract() -> Result<()> {
    let input =
        std::env::var("API_TEST_DATABASE_URL").context("API_TEST_DATABASE_URL is required")?;
    let mut url = test_url(&input)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await
        .map_err(|_| anyhow::anyhow!("cannot connect to discovery test database"))?;
    let nonce: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(&admin)
        .await?;
    let db = format!("mint_discovery_{}", nonce.simple());
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    url.set_path(&db);
    let result = std::panic::AssertUnwindSafe(async {
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect(url.as_str())
            .await
            .map_err(|_| anyhow::anyhow!("cannot connect to isolated discovery test database"))?;
        let result = async {
            migrate(&pool).await?;
            exercise(&pool).await
        }
        .await;
        pool.close().await;
        result
    })
    .catch_unwind()
    .await;
    let cleanup = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await;
    admin.close().await;
    cleanup.context("failed to drop isolated discovery test database")?;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
